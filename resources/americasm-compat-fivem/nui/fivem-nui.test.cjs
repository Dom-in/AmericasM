"use strict";

const test = require("node:test");
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const vm = require("node:vm");

const SCRIPT_PATH = path.join(__dirname, "fivem-nui.js");
const SCRIPT_SRC = fs.readFileSync(SCRIPT_PATH, "utf8");

function createHarness() {
  const posted = [];
  const staticFetchCalls = [];
  const staticXhrCalls = [];
  const messageListeners = [];

  class FakeNativeXhr {
    open(method, url) {
      this._m = method;
      this._u = url;
    }
    send(body) {
      staticXhrCalls.push({ method: this._m, url: this._u, body });
      this.readyState = 4;
      this.status = 200;
      this.responseText = "static-xhr-ok";
      this.response = "static-xhr-ok";
      if (typeof this.onload === "function") {
        this.onload({ type: "load" });
      }
    }
    setRequestHeader() {}
    getResponseHeader() {
      return "text/css";
    }
    getAllResponseHeaders() {
      return "content-type: text/css\r\n";
    }
    addEventListener() {}
    abort() {
      this.aborted = true;
    }
  }

  const parentWindow = {
    postMessage(envelope, targetOrigin) {
      posted.push({ envelope, targetOrigin });
    },
  };

  const windowObj = {
    location: {
      href: "https://americasm-nui.local/demo-ui/ui/index.html",
      pathname: "/demo-ui/ui/index.html",
    },
    parent: parentWindow,
    setTimeout,
    clearTimeout,
    URL,
    Request,
    AbortController,
    DOMException,
    URLSearchParams,
    TextDecoder,
    addEventListener(type, fn, capture) {
      if (type === "message") {
        messageListeners.push({ fn, capture: Boolean(capture) });
      }
    },
    fetch(input, init) {
      staticFetchCalls.push({ input, init });
      return Promise.resolve({
        ok: true,
        status: 200,
        text: () => Promise.resolve("static-fetch-ok"),
      });
    },
    XMLHttpRequest: FakeNativeXhr,
  };

  const context = vm.createContext({
    window: windowObj,
    URL,
    Request,
    AbortController,
    DOMException,
    URLSearchParams,
    TextDecoder,
    Uint8Array,
    ArrayBuffer,
    setTimeout,
    clearTimeout,
    console,
  });

  vm.runInContext(SCRIPT_SRC, context, { filename: "fivem-nui.js" });

  function deliverHostMessage(data) {
    let stopped = false;
    const ev = {
      source: parentWindow,
      data,
      stopImmediatePropagation() {
        stopped = true;
      },
    };
    for (const entry of messageListeners) {
      entry.fn(ev);
      if (stopped) {
        break;
      }
    }
    return { stopped };
  }

  return {
    window: windowObj,
    posted,
    staticFetchCalls,
    staticXhrCalls,
    deliverHostMessage,
  };
}

function plain(v) {
  return JSON.parse(JSON.stringify(v));
}

test("R07: string POST bridges JSON payload and resolves response", async () => {
  const h = createHarness();
  const promise = h.window.fetch("https://demo-ui/buy", {
    method: "POST",
    body: JSON.stringify({ sku: "coffee", count: 2 }),
  });

  await new Promise((r) => setImmediate(r));
  assert.equal(h.posted.length, 1);
  assert.equal(h.posted[0].envelope.callback, "buy");
  assert.deepEqual(plain(h.posted[0].envelope.payload), { sku: "coffee", count: 2 });

  h.deliverHostMessage({
    __nuiReply: true,
    reqId: h.posted[0].envelope.reqId,
    ok: true,
    data: { receipt: 42 },
  });

  const resp = await promise;
  assert.equal(resp.ok, true);
  assert.deepEqual(plain(await resp.json()), { receipt: 42 });
});

test("R07: Request POST preserves body and method", async () => {
  const h = createHarness();
  const req = new Request("https://demo-ui/submitOrder", {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ item: "water", qty: 3 }),
  });

  const promise = h.window.fetch(req);
  await new Promise((r) => setTimeout(r, 10));

  assert.equal(h.posted.length, 1);
  assert.equal(h.posted[0].envelope.callback, "submitOrder");
  assert.deepEqual(plain(h.posted[0].envelope.payload), { item: "water", qty: 3 });

  h.deliverHostMessage({
    __nuiReply: true,
    reqId: h.posted[0].envelope.reqId,
    ok: true,
    data: { accepted: true },
  });

  const resp = await promise;
  assert.deepEqual(plain(await resp.json()), { accepted: true });
});

test("R07: GET without body succeeds; GET with body and unsupported methods reject explicitly", async () => {
  const h = createHarness();

  const getPromise = h.window.fetch("https://demo-ui/getConfig");
  await new Promise((r) => setImmediate(r));
  assert.equal(h.posted.length, 1);
  assert.equal(h.posted[0].envelope.callback, "getConfig");
  assert.deepEqual(plain(h.posted[0].envelope.payload), {});
  h.deliverHostMessage({
    __nuiReply: true,
    reqId: h.posted[0].envelope.reqId,
    ok: true,
    data: { theme: "flat" },
  });
  assert.deepEqual(plain(await (await getPromise).json()), { theme: "flat" });

  await assert.rejects(
    () =>
      h.window.fetch("https://demo-ui/getConfig", {
        method: "GET",
        body: JSON.stringify({ illegal: true }),
      }),
    /TypeError|GET.*body|body/i
  );

  await assert.rejects(
    () =>
      h.window.fetch("https://demo-ui/remove", {
        method: "DELETE",
      }),
    /unsupported|method|DELETE/i
  );
  assert.equal(h.posted.length, 1, "rejected requests must never post to host");
});

test("R07: fetch AbortController rejects with AbortError and ignores late host replies", async () => {
  const h = createHarness();
  let pageSawReply = false;
  h.window.addEventListener("message", () => {
    pageSawReply = true;
  });

  // 1. Pre-aborted signal never posts to host.
  const preAborted = new AbortController();
  preAborted.abort();
  await assert.rejects(
    () =>
      h.window.fetch("https://demo-ui/never", {
        method: "POST",
        body: "{}",
        signal: preAborted.signal,
      }),
    (err) => err && err.name === "AbortError"
  );
  assert.equal(h.posted.length, 0);

  // 2. Abort while in-flight rejects promptly and ignores late reply.
  const ctrl = new AbortController();
  const pendingPromise = h.window.fetch("https://demo-ui/slow", {
    method: "POST",
    body: JSON.stringify({ step: 1 }),
    signal: ctrl.signal,
  });
  await new Promise((r) => setImmediate(r));
  assert.equal(h.posted.length, 1);
  const reqId = h.posted[0].envelope.reqId;

  ctrl.abort();
  await assert.rejects(
    () => pendingPromise,
    (err) => err && err.name === "AbortError"
  );

  const delivery = h.deliverHostMessage({
    __nuiReply: true,
    reqId,
    ok: true,
    data: { late: true },
  });
  assert.equal(delivery.stopped, true, "late __nuiReply must still be swallowed from page listeners");
  assert.equal(pageSawReply, false);
});

test("R07: XHR timeout and abort cancel pending callbacks and ignore late replies", async () => {
  const h = createHarness();

  // 1. XHR timeout
  const xhrTimeout = new h.window.XMLHttpRequest();
  let timedOut = false;
  let loaded = false;
  xhrTimeout.timeout = 25;
  xhrTimeout.ontimeout = () => {
    timedOut = true;
  };
  xhrTimeout.onload = () => {
    loaded = true;
  };
  xhrTimeout.open("POST", "https://demo-ui/hang");
  xhrTimeout.send(JSON.stringify({ x: 1 }));

  await new Promise((r) => setTimeout(r, 60));
  assert.equal(timedOut, true, "XHR must fire ontimeout");
  assert.equal(loaded, false, "timed-out XHR must not fire onload");
  assert.equal(xhrTimeout.status, 0);

  // Late reply after timeout must NOT trigger onload!
  h.deliverHostMessage({
    __nuiReply: true,
    reqId: h.posted[0].envelope.reqId,
    ok: true,
    data: { late: "timeout" },
  });
  await new Promise((r) => setTimeout(r, 10));
  assert.equal(loaded, false, "late reply after XHR timeout must be ignored");

  // 2. XHR abort
  const xhrAbort = new h.window.XMLHttpRequest();
  let aborted = false;
  let abortLoaded = false;
  xhrAbort.onabort = () => {
    aborted = true;
  };
  xhrAbort.onload = () => {
    abortLoaded = true;
  };
  xhrAbort.open("POST", "https://demo-ui/cancelMe");
  xhrAbort.send(JSON.stringify({ y: 2 }));
  xhrAbort.abort();

  assert.equal(aborted, true, "XHR must fire onabort");
  h.deliverHostMessage({
    __nuiReply: true,
    reqId: h.posted[1].envelope.reqId,
    ok: true,
    data: { late: "abort" },
  });
  await new Promise((r) => setTimeout(r, 10));
  assert.equal(abortLoaded, false, "late reply after XHR abort must be ignored");
});

test("R07: ordinary static fetch and XHR loads pass through untouched", async () => {
  const h = createHarness();
  const resp = await h.window.fetch("https://americasm-nui.local/demo-ui/assets/data.json");
  assert.equal(await resp.text(), "static-fetch-ok");
  assert.equal(h.staticFetchCalls.length, 1);
  assert.equal(h.posted.length, 0);

  const xhr = new h.window.XMLHttpRequest();
  let text = "";
  xhr.onload = () => {
    text = xhr.responseText;
  };
  xhr.open("GET", "https://americasm-nui.local/demo-ui/ui/style.css");
  xhr.send();
  assert.equal(text, "static-xhr-ok");
  assert.equal(h.staticXhrCalls.length, 1);
  assert.equal(h.posted.length, 0);
});
