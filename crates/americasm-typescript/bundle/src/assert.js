// The compiler's own sanity checks.
const assert = (v, m) => { if (!v) throw m instanceof Error ? m : new Error(m || "assertion failed"); };
module.exports = Object.assign(assert, { ok: assert, equal: (a, b, m) => assert(a == b, m), strictEqual: (a, b, m) => assert(a === b, m), fail: (m) => assert(false, m), AssertionError: Error });
