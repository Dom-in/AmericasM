// compile(json) -> json, called from ../../src/lib.rs. Everything lives in memory.
//
// in:  { files: { "client/main.ts": text }, types: { "server.d.ts": text }, entry, strict,
//        jsxFactory, blocked: ["server/..."], visible: ["shared/..."], scope,
//        wholeLibrary }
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

/** Every name that `start` leads to, itself included. */
function reach(start, next) {
  const found = new Set([start]);
  for (const name of found) for (const other of next(name)) found.add(other);
  return found;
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
    // Scripts share one copy of the language library, so it has to have what each of them needs.
    luaLibImport: input.wholeLibrary
      ? tstl.LuaLibImportKind.Require
      : tstl.LuaLibImportKind.RequireMinimal,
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
      // The resource's other scripts share their globals with this one.
      ...input.visible.map((name) => ROOT + name),
      ROOT + input.entry,
    ],
    options,
    host,
  });
  // Each listed script reports its own problems, so only this one and what it imports count here.
  const own = reach(ROOT + input.entry, (name) =>
    ts
      .preProcessFile(read(name) ?? "")
      .importedFiles.map((i) => ts.resolveModuleName(i.fileName, name, options, host).resolvedModule)
      .filter((m) => m && m.resolvedFileName.startsWith(ROOT))
      .map((m) => m.resolvedFileName),
  );
  for (const name of declarations) own.add(ROOT + name);
  const mine = (d) => !d.file || own.has(d.file.fileName);
  const checks = input.check
    ? [...program.getGlobalDiagnostics(), ...program.getSemanticDiagnostics()].filter(mine)
    : [];
  const syntax = program.getSyntacticDiagnostics().filter(mine);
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
    }).diagnostics.filter(mine);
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

  // Only what the Lua loads goes along: an import that is used for types alone leaves no trace.
  const stem = (name) => name.replace(/\.(tsx?|json|[mc]ts)$/, "");
  const entry = stem(input.entry);
  const needed = reach(entry, (name) =>
    [...(emitted[name + ".lua"] ?? "").matchAll(/require\("([^"]+)"\)/g)]
      .map((m) => m[1].replaceAll(".", "/"))
      .filter((other) => emitted[other + ".lua"] !== undefined),
  );
  needed.delete(entry);
  const sources = new Map(
    program
      .getSourceFiles()
      .filter((f) => f.fileName.startsWith(ROOT) && !f.isDeclarationFile)
      .map((f) => [stem(f.fileName.slice(ROOT.length)), f.fileName.slice(ROOT.length)]),
  );
  // Server files must never end up in what players download.
  for (const name of needed) {
    const file = sources.get(name);
    if (input.blocked.includes(file)) {
      diagnostics.push({
        level: "error",
        file: input.entry,
        line: 0,
        column: 0,
        code: 0,
        text: `this script is sent to players, so it must not import the server file ${file}`,
      });
    }
  }
  if (diagnostics.some((d) => d.level === "error")) {
    return JSON.stringify({ lua: "", modules: [], diagnostics });
  }

  const aligned = (name) =>
    emitted[name + ".lua.map"]
      ? align(emitted[name + ".lua"], JSON.parse(emitted[name + ".lua.map"]))
      : emitted[name + ".lua"].split("\n");
  const others = [...needed].filter((name) => name !== "lualib_bundle").sort();
  const lualib = needed.has("lualib_bundle") && emitted["lualib_bundle.lua"].replace(/^ +/gm, "");
  const main = aligned(entry);
  if (!others.length && !lualib) {
    return JSON.stringify({ lua: main.join("\n") + "\n", modules: [], diagnostics });
  }

  // One file that holds every module. `require` finds them by the name the compiler gave them, and
  // the scripts of a resource share what they loaded, as imports of one file should.
  const key = (name) => JSON.stringify(name.replaceAll("/", "."));
  const scope = JSON.stringify(input.scope);
  const lines = main;
  lines[0] =
    `____ts_loaded = ____ts_loaded or {} ____ts_loaded[${scope}] = ____ts_loaded[${scope}] or {} ` +
    `local ____modules, ____loaded = {}, ____ts_loaded[${scope}] ` +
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
    modules.push({ file: sources.get(name) ?? name, firstLine: base + 1 });
  }
  if (lualib) lines.push("____modules.lualib_bundle = function(...)", ...lualib.split("\n"), "end");
  lines.push(`return require(${key(entry)})`);
  return JSON.stringify({ lua: lines.join("\n") + "\n", modules, diagnostics });
};
globalThis.compilerVersions = versions;
