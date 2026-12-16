// compile(json) -> json, called from ../../src/lib.rs. Everything lives in memory.
//
// in:  { files: { "client/main.ts": text }, types: { "server.d.ts": text }, entry, strict,
//        jsxFactory, blocked: ["server/..."] }
// out: { lua, modules: [{ file, firstLine }], diagnostics: [{ level, file, line, column, code,
//        text }] }
"use strict";
const ts = require("typescript");
const tstl = require("typescript-to-lua");
const { files: builtin, versions } = require("builtin-files");

const ROOT = "/resource/";
const TYPES = "/types/";
// Imported files start at the next multiple of this, so a line number tells which file it is.
const MODULE_STEP = 1000;

const parsed = new Map();
function builtinSource(name, text, version) {
  let source = parsed.get(name);
  if (!source || source.text !== text) {
    source = ts.createSourceFile(name, text, version);
    parsed.set(name, source);
  }
  return source;
}

/** For each line of `lua`, the line of the TypeScript file it came from (both from 1). */
function sourceLines(map) {
  const digits = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
  const lines = [];
  let source = 0;
  let line = 0;
  for (const group of map.mappings.split(";")) {
    let first;
    for (const segment of group ? group.split(",") : []) {
      const values = [];
      let value = 0;
      let shift = 0;
      for (const c of segment) {
        const d = digits.indexOf(c);
        value += (d & 31) << shift;
        shift += 5;
        if (!(d & 32)) {
          values.push(value & 1 ? -(value >> 1) : value >> 1);
          value = shift = 0;
        }
      }
      if (values.length >= 4) {
        source += values[1];
        line += values[2];
        first ??= line + 1;
      }
    }
    lines.push(first);
  }
  return lines;
}

/**
 * Lays the Lua out so each statement sits on its TypeScript line, so line numbers match. Lua does
 * not care where a line ends, and errors then name the right line. Generated code holds no
 * comments and no strings over several lines.
 */
function align(lua, map) {
  const from = sourceLines(map);
  const out = [];
  lua.split("\n").forEach((text, i) => {
    const code = text.trim();
    if (!code) return;
    const want = from[i] === undefined ? 0 : from[i] - 1;
    while (out.length <= want) out.push("");
    const last = out.length - 1;
    out[last] = out[last] ? out[last] + " " + code : code;
  });
  return out;
}

globalThis.compile = (json) => {
  const input = JSON.parse(json);
  const read = (name) =>
    name.startsWith(ROOT)
      ? input.files[name.slice(ROOT.length)]
      : name.startsWith(TYPES)
        ? input.types[name.slice(TYPES.length)]
        : builtin[name];
  const exists = (name) => read(name) !== undefined;
  const options = {
    target: ts.ScriptTarget.ESNext,
    module: ts.ModuleKind.ESNext,
    moduleResolution: ts.ModuleResolutionKind.Bundler,
    allowImportingTsExtensions: true,
    resolveJsonModule: true,
    experimentalDecorators: true,
    strict: input.strict,
    skipLibCheck: true,
    types: [],
    lib: ["lib.esnext.d.ts"],
    jsx: ts.JsxEmit.React,
    jsxFactory: input.jsxFactory,
    jsxFragmentFactory: "Fragment",
    rootDir: ROOT,
    outDir: "/out",
    sourceMap: true,
    removeComments: true,
    luaTarget: tstl.LuaTarget.Lua54,
    luaLibImport: tstl.LuaLibImportKind.RequireMinimal,
    noImplicitSelf: true,
    noHeader: true,
  };
  const directories = new Set();
  for (const name of Object.keys(input.files)) {
    const parts = (ROOT + name).split("/");
    while (parts.pop() !== undefined && parts.length) directories.add(parts.join("/"));
  }
  const host = {
    fileExists: exists,
    readFile: read,
    directoryExists: (name) => directories.has(name.replace(/\/$/, "")),
    getDirectories: () => [],
    getCurrentDirectory: () => ROOT,
    getCanonicalFileName: (name) => name,
    useCaseSensitiveFileNames: () => true,
    getNewLine: () => "\n",
    getDefaultLibFileName: () => "/lib/lib.esnext.d.ts",
    getDefaultLibLocation: () => "/lib",
    writeFile() {},
    getSourceFile(name, version) {
      const text = read(name);
      if (text === undefined) return undefined;
      return name.startsWith(ROOT)
        ? ts.createSourceFile(name, text, version)
        : builtinSource(name, text, version);
    },
  };
  const declarations = Object.keys(input.files).filter((name) => /\.d\.[mc]?ts$/.test(name));
  const program = ts.createProgram({
    rootNames: [
      "/lib/lua-language.d.ts",
      ...Object.keys(input.types).map((name) => TYPES + name),
      ...declarations.map((name) => ROOT + name),
      ROOT + input.entry,
    ],
    options,
    host,
  });
  const checks = input.check
    ? [...program.getGlobalDiagnostics(), ...program.getSemanticDiagnostics()]
    : [];
  const syntax = program.getSyntacticDiagnostics();
  const emitted = {};
  let built = [];
  if (!syntax.length) {
    const emitHost = {
      directoryExists: host.directoryExists,
      fileExists: exists,
      getCurrentDirectory: host.getCurrentDirectory,
      readFile: read,
      writeFile() {},
    };
    built = new tstl.Transpiler({ emitHost }).emit({
      program,
      writeFile(name, text) {
        emitted[name.slice("/out/".length)] = text;
      },
    }).diagnostics;
  }

  const diagnostics = [];
  const report = (fatal) => (d) => {
    const at =
      d.file && d.start !== undefined ? ts.getLineAndCharacterOfPosition(d.file, d.start) : undefined;
    diagnostics.push({
      level: fatal && d.category === ts.DiagnosticCategory.Error ? "error" : "warning",
      file: d.file ? d.file.fileName.replace(ROOT, "") : "",
      line: at ? at.line + 1 : 0,
      column: at ? at.character + 1 : 0,
      code: typeof d.code === "number" ? d.code : 0,
      text: ts.flattenDiagnosticMessageText(d.messageText, "\n"),
    });
  };
  ts.sortAndDeduplicateDiagnostics(syntax).forEach(report(true));
  ts.sortAndDeduplicateDiagnostics(checks).forEach(report(false));
  ts.sortAndDeduplicateDiagnostics(built).forEach(report(true));

  // Server files must never end up in what players download.
  const used = program.getSourceFiles().map((f) => f.fileName).filter((n) => n.startsWith(ROOT) && !/\.d\.[mc]?ts$/.test(n));
  for (const name of used.map((n) => n.slice(ROOT.length))) {
    if (input.blocked.includes(name)) {
      diagnostics.push({ level: "error", file: name, line: 0, column: 0, code: 0, text: `${input.entry} is sent to players and must not import the server file ${name}` });
    }
  }
  if (diagnostics.some((d) => d.level === "error")) {
    return JSON.stringify({ lua: "", modules: [], diagnostics });
  }

  const stem = (name) => name.replace(/\.(tsx?|json|[mc]ts)$/, "");
  const entry = stem(input.entry);
  const aligned = (name) =>
    emitted[name + ".lua.map"]
      ? align(emitted[name + ".lua"], JSON.parse(emitted[name + ".lua.map"]))
      : emitted[name + ".lua"].split("\n");
  const others = Object.keys(emitted)
    .filter((name) => name.endsWith(".lua") && name !== entry + ".lua" && name !== "lualib_bundle.lua")
    .map((name) => name.slice(0, -".lua".length))
    .sort();
  const lualib = emitted["lualib_bundle.lua"];
  const main = aligned(entry);
  if (!others.length && !lualib) {
    return JSON.stringify({ lua: main.join("\n") + "\n", modules: [], diagnostics });
  }

  // One file that holds every module. `require` finds them by the name the compiler gave them.
  const key = (name) => JSON.stringify(name.replaceAll("/", "."));
  const lines = main;
  lines[0] =
    "local ____modules, ____loaded = {}, {} " +
    "local function require(name) local m = ____loaded[name] if not m then " +
    'local load = ____modules[name] or error("module " .. name .. " was not found", 2) ' +
    "m = { load(name) } ____loaded[name] = m end return m[1] end " +
    `____modules[${key(entry)}] = function(...) ` +
    lines[0];
  lines.push("end");
  const modules = [];
  for (const name of others) {
    const base = Math.ceil((lines.length + 1) / MODULE_STEP) * MODULE_STEP;
    while (lines.length < base) lines.push("");
    const code = aligned(name);
    code[0] = `____modules[${key(name)}] = function(...) ` + (code[0] ?? "");
    lines.push(...code, "end");
    const file = used.find((n) => stem(n.slice(ROOT.length)) === name);
    modules.push({ file: file ? file.slice(ROOT.length) : name, firstLine: base + 1 });
  }
  if (lualib) lines.push("____modules.lualib_bundle = function(...)", ...lualib.split("\n"), "end");
  lines.push(`return require(${key(entry)})`);
  return JSON.stringify({ lua: lines.join("\n") + "\n", modules, diagnostics });
};
globalThis.compilerVersions = versions;
