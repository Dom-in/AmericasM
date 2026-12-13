"use strict";

const test = require("node:test");
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const vm = require("node:vm");

const repoRoot = path.resolve(__dirname, "../../..");
const lsAppJs = fs.readFileSync(path.join(repoRoot, "resources/americasm-loadingscreen/ui/app.js"), "utf8");
const lsHtml = fs.readFileSync(path.join(repoRoot, "resources/americasm-loadingscreen/ui/loading.html"), "utf8");
const lsCss = fs.readFileSync(path.join(repoRoot, "resources/americasm-loadingscreen/ui/style.css"), "utf8");
const coreAppJs = fs.readFileSync(path.join(repoRoot, "resources/americasm-core-ui/ui/app.js"), "utf8");
const coreCss = fs.readFileSync(path.join(repoRoot, "resources/americasm-core-ui/ui/style.css"), "utf8");

function makeStyleBag() {
  const props = new Map();
  return {
    setProperty(k, v) { props.set(k, String(v)); },
    getPropertyValue(k) { return props.get(k) || ""; },
  };
}

function makeEl(id) {
  const attrs = new Map();
  const classes = new Set();
  return {
    id,
    textContent: "",
    value: "",
    style: makeStyleBag(),
    dataset: {},
    classList: {
      add(...c) { c.forEach((x) => classes.add(x)); },
      remove(...c) { c.forEach((x) => classes.delete(x)); },
      toggle(c, f) { if (f) classes.add(c); else classes.delete(c); },
      contains(c) { return classes.has(c); },
    },
    setAttribute(k, v) { attrs.set(k, String(v)); },
    getAttribute(k) { return attrs.get(k) ?? null; },
    removeAttribute(k) { attrs.delete(k); },
    addEventListener() {},
    replaceChildren() {},
    appendChild() {},
    focus() {},
  };
}

test("U20: loadingscreen & core-ui have neutral defaults, focus-visible, high-contrast, and reduced-motion CSS", () => {
  for (const text of [lsHtml, lsAppJs]) {
    assert.doesNotMatch(text, /vice city|leonida|miami|los santos/i, "neutral default copy");
  }
  for (const css of [lsCss, coreCss]) {
    assert.match(css, /\[data-high-contrast="true"\]/);
    assert.match(css, /\[data-reduced-motion="true"\]/);
    assert.match(css, /:focus-visible/);
    assert.doesNotMatch(css, /linear-gradient|radial-gradient/i);
  }
});

test("U20: loadingscreen applies shared ui:accessibility profile to documentElement", () => {
  const docEl = makeEl("html");
  const winListeners = new Map();
  const win = {
    addEventListener(ev, fn) {
      if (!winListeners.has(ev)) winListeners.set(ev, []);
      winListeners.get(ev).push(fn);
    },
    setInterval() { return 1; },
    clearInterval() {},
  };
  const doc = {
    documentElement: docEl,
    getElementById(id) { return makeEl(id); },
  };
  vm.runInNewContext(lsAppJs, { window: win, document: doc, console, Date });

  for (const fn of winListeners.get("message") || []) {
    fn({
      data: {
        type: "ui:accessibility",
        textScale: 1.35,
        safeAreaInsetPx: 28,
        highContrast: true,
        reducedMotion: true,
      },
    });
  }

  assert.equal(docEl.style.getPropertyValue("--ui-text-scale"), "1.35");
  assert.equal(docEl.style.getPropertyValue("--ui-safe-inset"), "28px");
  assert.equal(docEl.getAttribute("data-high-contrast"), "true");
  assert.equal(docEl.getAttribute("data-reduced-motion"), "true");
});

test("U20: core-ui applies shared ui:accessibility profile to documentElement", () => {
  const docEl = makeEl("html");
  const winListeners = new Map();
  const parentWin = { postMessage() {} };
  const win = {
    location: { origin: "https://americasm-nui.local" },
    parent: parentWin,
    addEventListener(ev, fn) {
      if (!winListeners.has(ev)) winListeners.set(ev, []);
      winListeners.get(ev).push(fn);
    },
  };
  const doc = {
    documentElement: docEl,
    getElementById(id) { return makeEl(id); },
    querySelectorAll() { return []; },
    addEventListener() {},
  };
  vm.runInNewContext(coreAppJs, { window: win, document: doc, console });

  for (const fn of winListeners.get("message") || []) {
    fn({
      origin: "https://americasm-nui.local",
      source: parentWin,
      data: {
        type: "ui:accessibility",
        textScale: 1.25,
        safeAreaInsetPx: 20,
        highContrast: true,
        reducedMotion: true,
      },
    });
  }

  assert.equal(docEl.style.getPropertyValue("--ui-text-scale"), "1.25");
  assert.equal(docEl.style.getPropertyValue("--ui-safe-inset"), "20px");
  assert.equal(docEl.getAttribute("data-high-contrast"), "true");
  assert.equal(docEl.getAttribute("data-reduced-motion"), "true");
});
