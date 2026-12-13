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
    _listeners: listeners,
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
  function fireNodeEvent(id, ev, payload) {
    const node = map.get(id);
    if (!node || !node._listeners) return;
    for (const fn of node._listeners.get(ev) || []) fn(payload);
  }
  function fireDocEvent(ev, payload) {
    for (const fn of docListeners.get(ev) || []) fn(payload);
  }
  return { map, posted, sendHost, flushRaf, fireNodeEvent, fireDocEvent };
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

test("WW-02: host release message commits pointed slice without DOM Tab keyup, and tap-then-Tab picks active slice with seq", () => {
  const { posted, sendHost, flushRaf, fireNodeEvent, fireDocEvent } = bootWheelUi();
  posted.length = 0;

  // 1. Hold-point-release via host -weaponwheel release message (no DOM Tab keyup ever arrives).
  sendHost({
    action: "open",
    seq: 11,
    emptyHands: false,
    entries: [{ id: "1", hash: 100, label: "Pistol", group: "Pistol", icon: "pistol", held: false }],
  });
  flushRaf();
  posted.length = 0;

  // Point at top slice (centre is 260, 260; top slice is at x=260, y=60).
  fireNodeEvent("ww-backdrop", "mousemove", { clientX: 260, clientY: 60 });
  sendHost({ action: "release", seq: 11 });

  const picks = posted.filter((p) => p.envelope.callback === "pick");
  assert.equal(picks.length, 1, "host release must commit active slice without DOM Tab keyup");
  assert.equal(picks[0].envelope.payload.id, "1");
  assert.equal(picks[0].envelope.payload.seq, 11);

  // Duplicate DOM keyup after host release must be a no-op (idempotent single pick).
  fireDocEvent("keyup", { key: "Tab", preventDefault() {} });
  assert.equal(posted.filter((p) => p.envelope.callback === "pick").length, 1);

  // 2. Tap-mode: quick release with no active slice leaves wheel open; pointing + second Tab commits pick with seq.
  posted.length = 0;
  const realNow = Date.now;
  let fakeNow = 10_000;
  Date.now = () => fakeNow;
  try {
    sendHost({
      action: "open",
      seq: 12,
      emptyHands: false,
      entries: [{ id: "1", hash: 100, label: "Pistol", group: "Pistol", icon: "pistol", held: false }],
    });
    flushRaf();
    posted.length = 0;

    fakeNow += 50; // <= TAP_MS
    sendHost({ action: "release", seq: 12 });
    assert.equal(posted.length, 0, "quick tap with no slice active keeps wheel open");

    fireNodeEvent("ww-backdrop", "mousemove", { clientX: 260, clientY: 60 });
    fakeNow += 400; // > TAP_MS
    fireDocEvent("keydown", { key: "Tab", repeat: false, preventDefault() {} });
    const tapPicks = posted.filter((p) => p.envelope.callback === "pick");
    assert.equal(tapPicks.length, 1, "second Tab in tap-mode must pick pointed slice");
    assert.equal(tapPicks[0].envelope.payload.id, "1");
    assert.equal(tapPicks[0].envelope.payload.seq, 12);
  } finally {
    Date.now = realNow;
  }
});
