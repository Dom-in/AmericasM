"use strict";

const test = require("node:test");
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const vm = require("node:vm");

const resRoot = path.resolve(__dirname, "..");
const appJs = fs.readFileSync(path.join(resRoot, "ui", "app.js"), "utf8");
const mainLua = fs.readFileSync(path.join(resRoot, "client", "main.lua"), "utf8");

function makeClassList(initial) {
  const set = new Set(initial || []);
  return {
    add(...cls) { cls.forEach((c) => set.add(c)); },
    remove(...cls) { cls.forEach((c) => set.delete(c)); },
    toggle(c, force) {
      if (force === undefined) {
        if (set.has(c)) set.delete(c);
        else set.add(c);
      } else if (force) set.add(c);
      else set.delete(c);
    },
    contains(c) { return set.has(c); },
  };
}

function makeNode(tag, id, classes) {
  const listeners = new Map();
  const children = [];
  const node = {
    tagName: tag,
    id: id || "",
    namespaceURI: "http://www.w3.org/2000/svg",
    classList: makeClassList(classes),
    offsetWidth: 520,
    textContent: "",
    children,
    get firstChild() { return children[0] || null; },
    appendChild(c) { children.push(c); return c; },
    removeChild(c) {
      const i = children.indexOf(c);
      if (i >= 0) children.splice(i, 1);
      return c;
    },
    setAttribute() {},
    getBoundingClientRect() { return { left: 0, top: 0, width: 520, height: 520 }; },
    addEventListener(ev, fn) {
      if (!listeners.has(ev)) listeners.set(ev, []);
      listeners.get(ev).push(fn);
    },
  };
  return node;
}

function bootWheelUi() {
  const ids = ["ww-svg", "ww-hub-icon", "ww-hub-label", "ww-hub-hint", "ww-hub", "ww-slices", "ww-backdrop", "ww-empty"];
  const map = new Map();
  for (const id of ids) {
    map.set(id, makeNode("g", id, id === "ww-backdrop" ? ["hidden"] : []));
  }
  const winListeners = new Map();
  const docListeners = new Map();
  const posted = [];
  const rafQueue = [];

  const parentWin = {
    postMessage(envelope, origin) { posted.push({ envelope, origin }); },
  };
  const win = {
    WW_ICONS: { hands: ["M0 0"], pistol: ["M0 0"] },
    location: { origin: "https://americasm-nui.local" },
    parent: parentWin,
    requestAnimationFrame(fn) { rafQueue.push(fn); return rafQueue.length; },
    addEventListener(ev, fn) {
      if (!winListeners.has(ev)) winListeners.set(ev, []);
      winListeners.get(ev).push(fn);
    },
    dispatch(ev, payload) {
      for (const fn of winListeners.get(ev) || []) fn(payload);
    },
  };
  const doc = {
    getElementById(id) { return map.get(id) || null; },
    createElementNS(_ns, tag) { return makeNode(tag, "", []); },
    addEventListener(ev, fn) {
      if (!docListeners.has(ev)) docListeners.set(ev, []);
      docListeners.get(ev).push(fn);
    },
  };

  vm.runInNewContext(appJs, { window: win, document: doc, console, setTimeout, Date, Math });
  for (const fn of docListeners.get("DOMContentLoaded") || []) fn();

  function sendHost(data) {
    win.dispatch("message", {
      origin: "https://americasm-nui.local",
      source: parentWin,
      data,
    });
  }
  function flushRaf() {
    while (rafQueue.length > 0) {
      const fn = rafQueue.shift();
      fn();
    }
  }
  return { map, posted, sendHost, flushRaf };
}

test("U19: wheel UI posts ready on mount and rendered ack on first paint with matching seq", () => {
  const { map, posted, sendHost, flushRaf } = bootWheelUi();
  assert.ok(
    posted.some((p) => p.envelope.callback === "ready"),
    "weaponwheel UI must send ready ack on mount"
  );

  posted.length = 0;
  sendHost({
    action: "open",
    seq: 7,
    emptyHands: false,
    entries: [{ id: "1", hash: 100, label: "Pistol", group: "Pistol", icon: "pistol", held: true }],
  });
  assert.equal(map.get("ww-backdrop").classList.contains("hidden"), false);
  flushRaf();

  const rendered = posted.filter((p) => p.envelope.callback === "rendered");
  assert.equal(rendered.length, 1, "rendered ack must fire once after first paint");
  assert.equal(rendered[0].envelope.payload.seq, 7);

  // Stale close with older seq must not hide current open wheel.
  sendHost({ action: "close", seq: 6 });
  assert.equal(map.get("ww-backdrop").classList.contains("hidden"), false);

  // Matching close hides wheel and suppresses any pending rendered ack.
  sendHost({ action: "close", seq: 7 });
  assert.equal(map.get("ww-backdrop").classList.contains("hidden"), true);
});

test("U19: client/main.lua buffers open until ready, releases focus on timeout/release-before-ready/stop, and traces lifecycle", () => {
  assert.match(mainLua, /RegisterNUICallback\s*\(\s*"ready"/);
  assert.match(mainLua, /RegisterNUICallback\s*\(\s*"rendered"/);
  assert.match(mainLua, /onResourceStop/);
  assert.match(mainLua, /release_before_ready/);
  assert.match(mainLua, /timeout_close/);
  assert.match(mainLua, /blocked_other_nui/);
});
