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
  return {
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
}

function bootCarRadioUi() {
  const ids = ["rw-svg", "rw-hub-freq", "rw-hub-label", "rw-hub-hint", "rw-hub", "rw-slices", "rw-backdrop"];
  const map = new Map();
  for (const id of ids) {
    map.set(id, makeNode("g", id, id === "rw-backdrop" ? ["hidden"] : []));
  }
  const winListeners = new Map();
  const docListeners = new Map();
  const posted = [];
  const rafQueue = [];

  const parentWin = {
    postMessage(envelope, origin) { posted.push({ envelope, origin }); },
  };
  const win = {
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
    while (rafQueue.length > 0) rafQueue.shift()();
  }
  function fireNodeEvent(id, ev, payload) {
    const node = map.get(id);
    if (!node) return;
    for (const fn of node._listeners.get(ev) || []) fn(payload);
  }
  function fireDocEvent(ev, payload) {
    for (const fn of docListeners.get(ev) || []) fn(payload);
  }
  return { map, posted, sendHost, flushRaf, fireNodeEvent, fireDocEvent };
}

const STATIONS = [
  { id: "vice_fm", label: "Vice FM", genre: "80s / Synth", freq: "88.5" },
  { id: "leonida_wave", label: "Leonida Wave", genre: "Electronic", freq: "91.3" },
  { id: "key_rock", label: "Key Rock", genre: "Classic Rock", freq: "98.7" },
  { id: "comms_radio", label: "Comms Radio", genre: "Voice CH", freq: "CH", action: "comms" },
];

test("RAD-05: car radio wheel sends ready/rendered acks, commits hovered station on host Q release without DOM keyup, and supports tap-mode", () => {
  const { map, posted, sendHost, flushRaf, fireNodeEvent, fireDocEvent } = bootCarRadioUi();
  assert.ok(posted.some((p) => p.envelope.callback === "carRadioReady"));

  posted.length = 0;
  sendHost({
    action: "carRadioOpen",
    seq: 3,
    stations: STATIONS,
    activeStation: "off",
    voiceFreq: 50,
  });
  assert.equal(map.get("rw-backdrop").classList.contains("hidden"), false);
  flushRaf();
  assert.equal(posted.filter((p) => p.envelope.callback === "carRadioRendered").length, 1);
  assert.equal(posted[0].envelope.payload.seq, 3);

  // Hold-Q -> point at top slice (Vice FM at x=260, y=60) -> host -americasm_car_radio release.
  posted.length = 0;
  fireNodeEvent("rw-backdrop", "mousemove", { clientX: 260, clientY: 60 });
  sendHost({ action: "carRadioRelease", seq: 3 });

  const picks = posted.filter((p) => p.envelope.callback === "carRadioPick");
  assert.equal(picks.length, 1);
  assert.equal(picks[0].envelope.payload.id, "vice_fm");
  assert.equal(picks[0].envelope.payload.seq, 3);

  // Tap-mode: quick release with no hover keeps wheel open; second Q after pointing commits pick.
  const realNow = Date.now;
  let fakeNow = 20_000;
  Date.now = () => fakeNow;
  try {
    posted.length = 0;
    sendHost({ action: "carRadioOpen", seq: 4, stations: STATIONS, activeStation: "vice_fm", voiceFreq: 0 });
    flushRaf();
    posted.length = 0;

    fakeNow += 60;
    sendHost({ action: "carRadioRelease", seq: 4 });
    assert.equal(posted.length, 0, "quick Q tap keeps wheel open");

    fireNodeEvent("rw-hub", "click", { stopPropagation() {} });
    const offPicks = posted.filter((p) => p.envelope.callback === "carRadioPick");
    assert.equal(offPicks.length, 1);
    assert.equal(offPicks[0].envelope.payload.id, "off");
  } finally {
    Date.now = realNow;
  }

  // Client Lua strictly gates +americasm_car_radio on IsPlayerInVehicle().
  assert.match(mainLua, /RegisterKeyMapping\s*\(\s*"\+americasm_car_radio"/);
  assert.match(mainLua, /IsPlayerInVehicle/);
});
