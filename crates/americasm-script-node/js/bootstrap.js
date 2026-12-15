'use strict';
// AmericasM server host for JavaScript and TypeScript resources, run by a real Node.js.
// The server talks to it over stdin and stdout, one JSON message per line. A worker thread
// reads stdin into a shared queue so this thread can block on an answer (a call into a
// resource in another language) and still take calls the server makes back into Node.

const fs = require('node:fs');
const path = require('node:path');
const nodeModule = require('node:module');
const vm = require('node:vm');
const { Worker } = require('node:worker_threads');
const { StringDecoder } = require('node:string_decoder');

const QUEUE_BYTES = 8 << 20;
const MAX_LOG_CHARS = 8000;
const RESERVED_PREFIX = '__am:';

// ---- Output ---------------------------------------------------------------------------------

function writeLine(text) {
  const buf = Buffer.from(text + '\n', 'utf8');
  let off = 0;
  while (off < buf.length) {
    try {
      off += fs.writeSync(1, buf, off);
    } catch (e) {
      if (e.code !== 'EAGAIN') throw e;
    }
  }
}

function plain(key, value) {
  if (typeof value === 'bigint') return Number(value);
  if (typeof value === 'function' || typeof value === 'symbol') return null;
  if (value instanceof Map) return Object.fromEntries(value);
  if (value instanceof Set) return Array.from(value);
  if (ArrayBuffer.isView(value) && !(value instanceof DataView)) return Array.from(value);
  return value;
}

function send(msg) {
  writeLine(JSON.stringify(msg, plain));
}

// Script output goes to the server log; stdout carries only protocol lines.
let logResource = null;
function log(level, args) {
  let text = args
    .map((a) => (typeof a === 'string' ? a : require('node:util').inspect(a, { depth: 4 })))
    .join(' ');
  if (text.length > MAX_LOG_CHARS) text = text.slice(0, MAX_LOG_CHARS) + '...';
  send({ t: 'log', res: logResource, level, msg: text });
}
console.log = (...a) => log('info', a);
console.info = console.log;
console.debug = console.log;
console.warn = (...a) => log('warn', a);
console.error = (...a) => log('error', a);
console.trace = (...a) => log('error', [...a, new Error().stack]);
process.stdout.write = (chunk) => {
  log('info', [String(chunk).replace(/\n$/, '')]);
  return true;
};

// ---- Input ----------------------------------------------------------------------------------

// ctrl[0] = bytes written, ctrl[1] = bytes read (both only grow); data is a ring of
// length-prefixed UTF-8 messages.
const ctrlBuf = new SharedArrayBuffer(16);
const dataBuf = new SharedArrayBuffer(QUEUE_BYTES);
const ctrl = new BigInt64Array(ctrlBuf);
const data = new Uint8Array(dataBuf);

const READER = `
const { workerData, parentPort } = require('node:worker_threads');
const fs = require('node:fs');
const { StringDecoder } = require('node:string_decoder');
const ctrl = new BigInt64Array(workerData.ctrl);
const data = new Uint8Array(workerData.data);
const size = BigInt(data.length);
const nap = new Int32Array(new SharedArrayBuffer(4));
function put(text) {
  const body = Buffer.from(text, 'utf8');
  if (body.length + 4 > data.length / 2) {
    text = JSON.stringify({ t: 'oversize', bytes: body.length });
    return put(text);
  }
  const need = BigInt(body.length + 4);
  for (;;) {
    const read = Atomics.load(ctrl, 1);
    if (size - (Atomics.load(ctrl, 0) - read) >= need) break;
    Atomics.wait(ctrl, 1, read, 50);
  }
  const head = Buffer.alloc(4);
  head.writeUInt32LE(body.length, 0);
  let at = Number(Atomics.load(ctrl, 0) % size);
  for (const part of [head, body]) {
    const first = Math.min(part.length, data.length - at);
    data.set(part.subarray(0, first), at);
    data.set(part.subarray(first), 0);
    at = (at + part.length) % data.length;
  }
  Atomics.add(ctrl, 0, need);
  Atomics.notify(ctrl, 0);
  parentPort.postMessage(0);
}
const buf = Buffer.alloc(1 << 16);
const dec = new StringDecoder('utf8');
let pending = '';
for (;;) {
  let n;
  try {
    n = fs.readSync(0, buf, 0, buf.length, null);
  } catch (e) {
    if (e.code === 'EAGAIN') { Atomics.wait(nap, 0, 0, 5); continue; }
    if (e.code === 'EOF') n = 0; else throw e;
  }
  if (n === 0) { put('{"t":"eof"}'); break; }
  pending += dec.write(buf.subarray(0, n));
  let i;
  while ((i = pending.indexOf('\\n')) >= 0) {
    const line = pending.slice(0, i).trim();
    pending = pending.slice(i + 1);
    if (line) put(line);
  }
}
`;

function takeMessage() {
  const written = Atomics.load(ctrl, 0);
  let read = Atomics.load(ctrl, 1);
  if (read >= written) return undefined;
  const size = data.length;
  const copy = (at, len) => {
    const out = Buffer.alloc(len);
    const first = Math.min(len, size - at);
    out.set(data.subarray(at, at + first), 0);
    out.set(data.subarray(0, len - first), first);
    return out;
  };
  const at = Number(read % BigInt(size));
  const len = copy(at, 4).readUInt32LE(0);
  const body = copy((at + 4) % size, len);
  read += BigInt(len + 4);
  Atomics.store(ctrl, 1, read);
  Atomics.notify(ctrl, 1);
  return JSON.parse(body.toString('utf8'));
}

// ---- Values ---------------------------------------------------------------------------------

// Arguments cross the server as JSON: functions, undefined and cycles do not survive.
function clean(value) {
  if (value === undefined) return null;
  return JSON.parse(JSON.stringify(value, plain) ?? 'null');
}

// ---- Server mirror ---------------------------------------------------------------------------

const mirror = {
  players: [], // [{ id, identifiers: [] }]
  convars: Object.create(null),
  bags: new Map(), // "g" | "p:<id>" | "e:<id>" -> Map(key -> value)
};

function bagOf(target) {
  let bag = mirror.bags.get(target);
  if (!bag) {
    bag = new Map();
    mirror.bags.set(target, bag);
  }
  return bag;
}

function applyState(msg) {
  if (msg.players) mirror.players = msg.players;
  if (msg.convars) {
    mirror.convars = Object.create(null);
    for (const [k, v] of msg.convars) mirror.convars[k] = v;
  }
  if (msg.bags) {
    mirror.bags = new Map();
    for (const [target, key, value] of msg.bags) bagOf(target).set(key, value);
  }
}

// ---- Resources ------------------------------------------------------------------------------

const resources = new Map();
let eventCancelled = false;
let currentEventResource = null;
let nextRequest = 1;

function scriptName(res) {
  return res ? res.name : null;
}

function runGuarded(res, what, fn, args) {
  const prev = logResource;
  logResource = scriptName(res);
  try {
    return fn(...args);
  } catch (e) {
    log('error', [`${what}: ${e && e.stack ? e.stack : e}`]);
    return undefined;
  } finally {
    logResource = prev;
  }
}

function catchAsync(res, what, value) {
  if (value && typeof value.then === 'function') {
    value.then(undefined, (e) => {
      const prev = logResource;
      logResource = scriptName(res);
      log('error', [`${what}: ${e && e.stack ? e.stack : e}`]);
      logResource = prev;
    });
  }
}

// Blocks until the server answers request `id`, running the calls it makes back meanwhile.
function request(body) {
  const re = nextRequest++;
  send({ ...body, t: 'req', re });
  for (;;) {
    const msg = takeMessage();
    if (msg === undefined) {
      Atomics.wait(ctrl, 0, Atomics.load(ctrl, 0), 1000);
      continue;
    }
    if (msg.t === 'reply' && msg.re === re) return msg;
    handle(msg);
  }
}

function callExport(caller, target, name, args) {
  const local = resources.get(target);
  if (local) {
    const fn = local.exports.get(name);
    if (!fn) throw new Error(`export '${target}:${name}' not found`);
    return runGuarded(local, `export ${target}:${name}`, fn, clean(args));
  }
  const reply = request({ op: 'export', res: caller.name, target, name, args: clean(args) });
  if (!reply.ok) throw new Error(reply.err || `export '${target}:${name}' failed`);
  return reply.value;
}

function makeExports(res) {
  const register = (name, fn) => {
    if (typeof name !== 'string' || typeof fn !== 'function') {
      throw new TypeError('exports(name, fn) takes a name and a function');
    }
    res.exports.set(name, fn);
  };
  return new Proxy(register, {
    get(_t, target) {
      if (typeof target !== 'string') return undefined;
      return new Proxy(Object.create(null), {
        get(_o, name) {
          if (typeof name !== 'string' || name === 'then') return undefined;
          return (...args) => callExport(res, target, name, args);
        },
      });
    },
  });
}

function bagProxy(res, target) {
  return new Proxy(Object.create(null), {
    get(_o, key) {
      if (typeof key !== 'string') return undefined;
      if (key === 'set') {
        return (k, value, replicated) => setBag(res, target, k, value, replicated !== false);
      }
      const bag = mirror.bags.get(target);
      return bag && bag.has(key) ? bag.get(key) : undefined;
    },
    set(_o, key, value) {
      if (typeof key !== 'string') return false;
      setBag(res, target, key, value, true);
      return true;
    },
  });
}

function setBag(res, target, key, value, replicated) {
  const v = clean(value);
  bagOf(target).set(key, v);
  send({ t: 'op', op: 'bag', res: res.name, target, key, value: v, replicated: !!replicated });
}

function playerIds() {
  return mirror.players.map((p) => p.id);
}

function makeApi(res) {
  const on = (name, fn) => {
    if (typeof fn !== 'function') throw new TypeError(`on('${name}') needs a function`);
    let list = res.handlers.get(name);
    if (!list) {
      list = [];
      res.handlers.set(name, list);
      send({ t: 'op', op: 'handler', res: res.name, name });
    }
    list.push(fn);
    return fn;
  };
  const onNet = (name, fn) => {
    if (typeof name !== 'string' || name.startsWith(RESERVED_PREFIX)) {
      throw new Error(`'${name}' is reserved for the server and cannot be a net event`);
    }
    res.netEvents.add(name);
    if (fn !== undefined) on(name, fn);
    return fn;
  };
  const off = (name, fn) => {
    const list = res.handlers.get(name);
    if (!list) return;
    const at = list.indexOf(fn);
    if (at >= 0) list.splice(at, 1);
  };
  const emit = (name, ...args) => {
    send({ t: 'op', op: 'emit', res: res.name, name, args: clean(args) });
  };
  const emitNet = (name, target, ...args) => {
    const to = Number(target);
    send({ t: 'op', op: 'emitNet', res: res.name, name, target: Number.isFinite(to) ? to : -1, args: clean(args) });
  };
  const setTick = (fn) => {
    const id = res.nextTick++;
    res.ticks.set(id, fn);
    if (res.ticks.size === 1) send({ t: 'op', op: 'ticking', res: res.name, on: true });
    return id;
  };
  const clearTick = (id) => {
    res.ticks.delete(id);
    if (res.ticks.size === 0) send({ t: 'op', op: 'ticking', res: res.name, on: false });
  };
  const wait = (ms) => new Promise((r) => setTimeout(r, Math.max(0, Number(ms) || 0)));
  const player = (id) => {
    const pid = Number(id);
    return { state: bagProxy(res, `p:${pid}`), id: pid };
  };
  const entity = (id) => ({ state: bagProxy(res, `e:${Number(id)}`), id: Number(id) });
  const identifiers = (id) => {
    const p = mirror.players.find((q) => q.id === Number(id));
    return p ? p.identifiers.slice() : [];
  };
  const convar = (name, def) => {
    const v = mirror.convars[name];
    return v === undefined ? def : v;
  };
  const setConvar = (name, value, replicated) => {
    mirror.convars[name] = String(value);
    send({ t: 'op', op: 'convar', res: res.name, name: String(name), value: String(value), replicated: !!replicated });
  };
  const api = {
    on,
    onNet,
    AddEventHandler: on,
    RegisterNetEvent: onNet,
    addEventListener: on,
    addNetEventListener: onNet,
    RemoveEventHandler: off,
    removeEventListener: off,
    off,
    emit,
    TriggerEvent: emit,
    emitNet,
    TriggerClientEvent: emitNet,
    CancelEvent: () => {
      eventCancelled = true;
    },
    WasEventCanceled: () => eventCancelled,
    exports: makeExports(res),
    RegisterCommand: (name, fn, restricted) => {
      if (typeof fn !== 'function') throw new TypeError('RegisterCommand(name, fn, restricted)');
      const key = String(name).trim().toLowerCase();
      res.commands.set(key, { fn, restricted: !!restricted });
      send({ t: 'op', op: 'command', res: res.name, name: key, restricted: !!restricted });
    },
    GetCurrentResourceName: () => res.name,
    GetInvokingResource: () => currentEventResource,
    GetResourcePath: (name) => {
      const r = resources.get(name === undefined ? res.name : name);
      return r ? r.dir : null;
    },
    GetResourceState: (name) => (resources.has(name) ? 'started' : 'missing'),
    LoadResourceFile: (name, file) => {
      const r = resources.get(name);
      if (!r) return null;
      const full = path.resolve(r.dir, String(file));
      if (!full.startsWith(path.resolve(r.dir) + path.sep)) return null;
      try {
        return fs.readFileSync(full, 'utf8');
      } catch {
        return null;
      }
    },
    GetPlayers: () => playerIds().map(String),
    GetNumPlayerIndices: () => mirror.players.length,
    GetPlayerFromIndex: (i) => {
      const id = playerIds()[Number(i)];
      return id === undefined ? null : String(id);
    },
    GetPlayerIdentifiers: identifiers,
    GetNumPlayerIdentifiers: (id) => identifiers(id).length,
    GetPlayerIdentifier: (id, i) => identifiers(id)[Number(i)] ?? null,
    DropPlayer: (id, reason) => {
      send({ t: 'op', op: 'drop', res: res.name, target: Number(id), reason: String(reason ?? '') });
    },
    GetConvar: (name, def) => String(convar(String(name), def === undefined ? '' : def)),
    GetConvarInt: (name, def) => {
      const n = parseInt(convar(String(name), ''), 10);
      return Number.isNaN(n) ? (def ?? 0) : n;
    },
    SetConvar: (name, value) => setConvar(name, value, false),
    SetConvarReplicated: (name, value) => setConvar(name, value, true),
    GlobalState: bagProxy(res, 'g'),
    Player: player,
    Entity: entity,
    setTick,
    clearTick,
    Wait: wait,
    Delay: wait,
    GetGameTimer: () => Math.floor(performance.now()),
    IsDuplicityVersion: () => true,
    print: (...a) => log('info', a),
  };
  return api;
}

// ---- TypeScript -----------------------------------------------------------------------------

// The resource's own `typescript` package compiles everything (enums, namespaces, decorators).
// Without it, Node removes the types; syntax that needs code generated is then an error.
function compileTs(code, file) {
  let ts = null;
  try {
    ts = nodeModule.createRequire(file)('typescript');
  } catch {
    ts = null;
  }
  if (ts && typeof ts.transpileModule === 'function') {
    return ts.transpileModule(code, {
      fileName: file,
      compilerOptions: {
        module: ts.ModuleKind.CommonJS,
        target: ts.ScriptTarget.ES2022,
        esModuleInterop: true,
        inlineSourceMap: true,
      },
    }).outputText;
  }
  if (typeof nodeModule.stripTypeScriptTypes !== 'function') {
    throw new Error(
      `${file}: TypeScript needs Node.js 22.13 or newer (found ${process.version}), ` +
        "or the 'typescript' package in the resource (npm i -D typescript)",
    );
  }
  for (const mode of ['transform', 'strip']) {
    try {
      return nodeModule.stripTypeScriptTypes(code, { mode, sourceUrl: file });
    } catch (e) {
      if (e && e.code === 'ERR_INVALID_ARG_VALUE') continue;
      throw new Error(
        `${file}: ${e && e.message ? e.message : e}. Node only removes types; for enums, ` +
          "namespaces or parameter properties add the 'typescript' package to the resource " +
          '(npm i -D typescript)',
      );
    }
  }
  throw new Error(`${file}: this Node.js cannot compile TypeScript`);
}

// ---- Loading --------------------------------------------------------------------------------

function loadResource(msg) {
  if (resources.has(msg.res)) unloadResource(msg.res);
  const res = {
    name: msg.res,
    dir: msg.dir,
    handlers: new Map(),
    netEvents: new Set(),
    exports: new Map(),
    commands: new Map(),
    ticks: new Map(),
    nextTick: 1,
    timers: new Set(),
  };
  resources.set(res.name, res);
  const api = makeApi(res);
  const names = Object.keys(api);
  const prev = logResource;
  logResource = res.name;
  try {
    for (const rel of msg.files) {
      const file = path.resolve(res.dir, rel);
      let code = fs.readFileSync(file, 'utf8');
      if (/\.(c|m)?ts$/i.test(file)) code = compileTs(code, file);
      const localRequire = nodeModule.createRequire(file);
      const fakeModule = { exports: {} };
      const fn = vm.compileFunction(
        code,
        [...names, 'require', 'module', '__filename', '__dirname'],
        { filename: file },
      );
      const result = fn(
        ...names.map((n) => api[n]),
        localRequire,
        fakeModule,
        file,
        path.dirname(file),
      );
      catchAsync(res, rel, result);
    }
  } catch (e) {
    resources.delete(res.name);
    throw e;
  } finally {
    logResource = prev;
  }
  return res;
}

function unloadResource(name) {
  const res = resources.get(name);
  if (!res) return;
  dispatchTo(res, 'onResourceStop', [name], null);
  resources.delete(name);
}

function dispatchTo(res, name, args, src) {
  const list = res.handlers.get(name);
  if (!list || list.length === 0) return;
  for (const fn of list.slice()) {
    const prevSource = globalThis.source;
    globalThis.source = src;
    try {
      catchAsync(res, `event ${name}`, runGuarded(res, `event ${name}`, fn, clean(args)));
    } finally {
      globalThis.source = prevSource;
    }
  }
}

function dispatchEvent(msg) {
  const prevCancel = eventCancelled;
  const prevInvoker = currentEventResource;
  eventCancelled = false;
  currentEventResource = msg.from ?? null;
  try {
    for (const res of resources.values()) {
      // A client-sent event only reaches resources that registered it as a net event.
      if (msg.net && !res.netEvents.has(msg.name)) continue;
      dispatchTo(res, msg.name, msg.args || [], msg.src ?? '');
    }
    return eventCancelled;
  } finally {
    eventCancelled = prevCancel;
    currentEventResource = prevInvoker;
  }
}

function runCommand(msg) {
  for (const res of resources.values()) {
    const cmd = res.commands.get(msg.name);
    if (!cmd) continue;
    if (cmd.restricted && !msg.allowed) return { handled: true, denied: res.name };
    const out = runGuarded(res, `command ${msg.name}`, cmd.fn, [msg.src, msg.args || [], msg.raw || '']);
    catchAsync(res, `command ${msg.name}`, out);
    return { handled: true };
  }
  return { handled: false };
}

function runTicks() {
  for (const res of resources.values()) {
    for (const fn of res.ticks.values()) {
      catchAsync(res, 'tick', runGuarded(res, 'tick', fn, []));
    }
  }
}

function errorText(e) {
  return e && e.stack ? String(e.stack) : String(e);
}

function handle(msg) {
  switch (msg.t) {
    case 'load':
      try {
        loadResource(msg);
        send({ t: 'done', id: msg.id, ok: true });
      } catch (e) {
        send({ t: 'done', id: msg.id, ok: false, err: errorText(e) });
      }
      break;
    case 'unload':
      unloadResource(msg.res);
      send({ t: 'done', id: msg.id, ok: true });
      break;
    case 'event':
      send({ t: 'done', id: msg.id, ok: true, cancel: dispatchEvent(msg) });
      break;
    case 'call': {
      const res = resources.get(msg.res);
      const fn = res && res.exports.get(msg.name);
      if (!fn) {
        send({ t: 'done', id: msg.id, ok: false, missing: true });
        break;
      }
      const prevInvoker = currentEventResource;
      const prev = logResource;
      currentEventResource = msg.from ?? null;
      logResource = res.name;
      try {
        send({ t: 'done', id: msg.id, ok: true, value: clean(fn(...(msg.args || []))) });
      } catch (e) {
        send({ t: 'done', id: msg.id, ok: false, err: errorText(e) });
      } finally {
        currentEventResource = prevInvoker;
        logResource = prev;
      }
      break;
    }
    case 'cmd':
      send({ t: 'done', id: msg.id, ok: true, ...runCommand(msg) });
      break;
    case 'tick':
      runTicks();
      break;
    case 'state':
      applyState(msg);
      break;
    case 'eof':
      process.exit(0);
      break;
    default:
      break;
  }
}

function pump() {
  for (;;) {
    const msg = takeMessage();
    if (msg === undefined) return;
    handle(msg);
  }
}

const reader = new Worker(READER, { eval: true, workerData: { ctrl: ctrlBuf, data: dataBuf } });
reader.on('message', pump);
reader.on('error', (e) => {
  log('error', [`stdin reader failed: ${errorText(e)}`]);
  process.exit(70);
});
process.on('uncaughtException', (e) => log('error', [`uncaught: ${errorText(e)}`]));
process.on('unhandledRejection', (e) => log('error', [`unhandled rejection: ${errorText(e)}`]));
send({ t: 'ready', node: process.version });
