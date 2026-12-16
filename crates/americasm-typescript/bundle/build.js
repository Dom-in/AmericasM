// Packs the compiler, its Lua library and the language's type files into ../compiler.js.gz.
// Run `npm ci && npm run build` here after changing src/ or a version in package.json.
"use strict";
const esbuild = require("esbuild");
const fs = require("fs");
const path = require("path");
const zlib = require("zlib");

const check = process.argv.includes("--check");
function output(file, contents) {
  if (!check) {
    fs.writeFileSync(file, contents);
    return;
  }
  const matches = typeof contents === "string"
    ? fs.readFileSync(file, "utf8").replaceAll("\r\n", "\n") === contents
    : fs.readFileSync(file).equals(contents);
  if (!matches) throw new Error(`${file} differs from the locked rebuild`);
}

const modules = path.join(__dirname, "node_modules");
const files = {};
const tsLib = path.join(modules, "typescript", "lib");
for (const name of fs.readdirSync(tsLib)) {
  if (/^lib\.(es\d+|esnext|decorators).*\.d\.ts$/.test(name) && !name.includes(".full.")) {
    files["/lib/" + name] = fs.readFileSync(path.join(tsLib, name), "utf8");
  }
}
const luaLib = path.join(modules, "typescript-to-lua", "dist", "lualib", "universal");
for (const name of fs.readdirSync(luaLib)) {
  files["/tstl/dist/lualib/universal/" + name] = fs.readFileSync(path.join(luaLib, name), "utf8");
}
const extensions = "@typescript-to-lua/language-extensions/index.d.ts";
files["/lib/lua-language.d.ts"] = fs.readFileSync(path.join(modules, extensions), "utf8");
// Editors need the same file.
output(
  path.join(__dirname, "../../../sdk/typescript/lua.d.ts"),
  "// From @typescript-to-lua/language-extensions (MIT; see THIRD_PARTY_NOTICES.md).\n" +
    files["/lib/lua-language.d.ts"].replaceAll("\r\n", "\n"),
);
const versions = ["typescript", "typescript-to-lua"]
  .map((name) => `${name} ${require(path.join(modules, name, "package.json")).version}`)
  .join(", ");

// The compiler was written for Node. Nothing it does here needs a real file system.
const local = (name) => ({ path: path.join(__dirname, "src", name) });
const standIns = {
  name: "stand-ins",
  setup(build) {
    build.onResolve({ filter: /^builtin-files$/ }, () => ({ path: "files", namespace: "files" }));
    build.onLoad({ filter: /.*/, namespace: "files" }, () => ({
      contents: JSON.stringify({ files, versions }),
      loader: "json",
    }));
    build.onResolve({ filter: /^(node:)?path$/ }, () => local("path.js"));
    build.onResolve({ filter: /^(node:)?assert$/ }, () => local("assert.js"));
    build.onResolve({ filter: /^enhanced-resolve$/ }, () => local("resolve.js"));
    const unused = /^(node:)?(resolve|fs|fs\/promises|os|crypto|util|inspector|perf_hooks|module|url|buffer|stream|worker_threads|source-map-support)$/;
    build.onResolve({ filter: unused }, (args) => ({ path: args.path, namespace: "unused" }));
    build.onLoad({ filter: /.*/, namespace: "unused" }, () => ({ contents: "module.exports = {};" }));
  },
};

esbuild
  .build({
    entryPoints: [path.join(__dirname, "src", "main.js")],
    bundle: true,
    minify: true,
    write: false,
    format: "iife",
    platform: "neutral",
    mainFields: ["main"],
    target: "es2022",
    charset: "ascii",
    legalComments: "none",
    banner: { js: 'var noProcess = { platform: "linux", env: {} };' },
    define: { process: "noProcess", __dirname: '"/tstl/x"', __filename: '"/tstl/x/y.js"' },
    plugins: [standIns],
    logLevel: "warning",
  })
  .then((result) => {
    const packed = zlib.gzipSync(result.outputFiles[0].contents, { level: 9 });
    packed[9] = 255; // The operating system byte, so every machine writes the same file.
    output(path.join(__dirname, "..", "compiler.js.gz"), packed);
    console.log(`${versions}: ${result.outputFiles[0].contents.length} bytes, ${packed.length} packed`);
  });
