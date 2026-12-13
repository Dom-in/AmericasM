"use strict";

const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const vm = require("node:vm");

const APP_JS = fs.readFileSync(
  path.join(__dirname, "..", "ui", "app.js"),
  "utf8"
);

function createHarness() {
  let now = 1_000_000;
  let nextTimerId = 1;
  const intervals = new Map();
  const listeners = new Map();
  const elements = new Map();

  function makeEl(id) {
    const classes = new Set();
    return {
      id,
      textContent: "",
      style: {},
      classList: {
        add(c) {
          classes.add(c);
        },
        remove(c) {
          classes.delete(c);
        },
        contains(c) {
          return classes.has(c);
        },
      },
      replaceChildren() {},
    };
  }

  for (const id of [
    "ls-root",
    "ls-title",
    "ls-subtitle",
    "ls-tip-text",
    "ls-rules-list",
    "ls-links",
    "ls-stage",
    "ls-pct",
    "ls-bar-fill",
    "ls-elapsed",
  ]) {
    elements.set(id, makeEl(id));
  }

  const windowObj = {
    addEventListener(type, fn) {
      const list = listeners.get(type) || [];
      list.push(fn);
      listeners.set(type, list);
    },
    setInterval(fn, ms) {
      const id = nextTimerId++;
      intervals.set(id, { fn, ms });
      return id;
    },
    clearInterval(id) {
      intervals.delete(id);
    },
  };

  const sandbox = {
    window: windowObj,
    document: {
      getElementById(id) {
        return elements.get(id) || null;
      },
      documentElement: {
        style: { setProperty() {} },
      },
      createDocumentFragment() {
        return { appendChild() {} };
      },
      createElement() {
        return { className: "", textContent: "" };
      },
    },
    Date: {
      now() {
        return now;
      },
    },
    console,
  };

  vm.runInNewContext(APP_JS, sandbox);

  return {
    intervals,
    elements,
    advanceSec(s) {
      now += s * 1000;
      for (const { fn } of Array.from(intervals.values())) {
        fn();
      }
    },
    dispatch(type, event) {
      for (const fn of listeners.get(type) || []) {
        fn(event);
      }
    },
  };
}

// 1. loading:shutdown clears interval cleanly and hides root.
{
  const h = createHarness();
  assert.equal(h.intervals.size, 1, "elapsedTimer starts active");
  h.advanceSec(5);
  assert.equal(h.elements.get("ls-elapsed").textContent, "Elapsed 00:05");
  h.dispatch("message", { data: { type: "loading:shutdown" } });
  assert.equal(h.intervals.size, 0, "loading:shutdown must clear elapsedTimer");
  assert.equal(h.elements.get("ls-root").classList.contains("hidden"), true);
}

// 2. enabled=false in loading:config also stops interval cleanly.
{
  const h = createHarness();
  assert.equal(h.intervals.size, 1);
  h.dispatch("message", {
    data: { type: "loading:config", config: { enabled: false } },
  });
  assert.equal(h.intervals.size, 0, "disabled config must clear elapsedTimer");
}

// 3. pagehide / beforeunload clears interval even if shutdown message was missed.
{
  const h = createHarness();
  assert.equal(h.intervals.size, 1);
  h.dispatch("pagehide", {});
  assert.equal(h.intervals.size, 0, "pagehide must clear elapsedTimer");
}

// 4. Safety cap (300s) auto-stops leaked interval if loading:shutdown was dropped before load.
{
  const h = createHarness();
  assert.equal(h.intervals.size, 1);
  h.advanceSec(300);
  assert.equal(
    h.intervals.size,
    0,
    "RES-BUG-02: elapsedTimer must auto-stop at 300s cap if loading:shutdown was missed"
  );
}

console.log("PASS: americasm-loadingscreen timer cleanup tests (4/4)");
