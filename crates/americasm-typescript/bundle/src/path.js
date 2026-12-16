// The parts of Node's posix `path` the compiler uses. All its paths are "/"-separated.
const normalize = (p) => {
  const abs = p.startsWith("/"), out = [];
  for (const s of p.split("/")) { if (!s || s === ".") continue; if (s === "..") { if (out.length && out.at(-1) !== "..") out.pop(); else if (!abs) out.push(s); } else out.push(s); }
  return (abs ? "/" : "") + out.join("/") || (abs ? "/" : ".");
};
const isAbsolute = (p) => p.startsWith("/");
const join = (...a) => normalize(a.filter(Boolean).join("/"));
const resolve = (...a) => { let r = ""; for (const p of a) r = isAbsolute(p) ? p : r + "/" + p; return normalize(isAbsolute(r) ? r : "/" + r); };
const basename = (p, ext) => { const b = p.slice(p.lastIndexOf("/") + 1); return ext && b.endsWith(ext) ? b.slice(0, -ext.length) : b; };
const dirname = (p) => { const i = p.lastIndexOf("/"); return i < 0 ? "." : i === 0 ? "/" : p.slice(0, i); };
const extname = (p) => { const b = basename(p), i = b.lastIndexOf("."); return i > 0 ? b.slice(i) : ""; };
const relative = (f, t) => { const a = resolve(f).split("/").filter(Boolean), b = resolve(t).split("/").filter(Boolean); let i = 0; while (i < a.length && i < b.length && a[i] === b[i]) i++; return [...a.slice(i).map(() => ".."), ...b.slice(i)].join("/"); };
const parse = (p) => ({ root: isAbsolute(p) ? "/" : "", dir: dirname(p), base: basename(p), ext: extname(p), name: basename(p, extname(p)) });
module.exports = { normalize, isAbsolute, join, resolve, basename, dirname, extname, relative, parse, sep: "/", delimiter: ":" };
module.exports.posix = module.exports;
