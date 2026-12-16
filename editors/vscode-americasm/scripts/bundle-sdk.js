// Copies the generated SDK files (see tools/gen-api.sh) and the license into the extension.
"use strict";
const fs = require("fs");
const path = require("path");

const root = path.join(__dirname, "..", "..", "..");
const out = path.join(__dirname, "..", "sdk");
fs.mkdirSync(out, { recursive: true });
for (const name of ["americasm.d.ts", "americasm_natives.lua", "americasm_named_natives.lua"]) {
  fs.copyFileSync(path.join(root, "sdk", name), path.join(out, name));
}
fs.mkdirSync(path.join(out, "typescript"), { recursive: true });
for (const name of fs.readdirSync(path.join(root, "sdk", "typescript"))) {
  fs.copyFileSync(path.join(root, "sdk", "typescript", name), path.join(out, "typescript", name));
}
fs.copyFileSync(path.join(root, "LICENSE"), path.join(__dirname, "..", "LICENSE"));
console.log(`Bundled SDK files into ${out}`);
