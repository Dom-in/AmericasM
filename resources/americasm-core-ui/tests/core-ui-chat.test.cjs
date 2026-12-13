"use strict";

const test = require("node:test");
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const vm = require("node:vm");

const resRoot = path.resolve(__dirname, "..");
const appJs = fs.readFileSync(path.join(resRoot, "ui", "app.js"), "utf8");
const styleCss = fs.readFileSync(path.join(resRoot, "ui", "style.css"), "utf8");
const bridgeLua = fs.readFileSync(path.join(resRoot, "client", "nui_bridge.lua"), "utf8");

function makeClassList(initial) {
  const set = new Set(initial || []);
  return {
    add(...cls) { cls.forEach((c) => set.add(c)); },
    remove(...cls) { cls.forEach((c) => set.delete(c)); },
    toggle(c, force) {
      if (force === undefined) {
        if (set.has(c)) set.delete(c);
        else set.add(c);
      } else if (force) {
        set.add(c);
      } else {
        set.delete(c);
      }
    },
    contains(c) { return set.has(c); },
  };
}

function makeElement(tag, id, classes) {
  const listeners = new Map();
  const attrs = new Map();
  const styleProps = new Map();
  const children = [];
  const el = {
    tagName: tag.toUpperCase(),
    id: id || "",
    className: (classes || []).join(" "),
    classList: makeClassList(classes),
    dataset: {},
    value: "",
    textContent: "",
    disabled: false,
    focused: false,
    scrollTop: 0,
    scrollHeight: 100,
    clientHeight: 100,
    children,
    get childElementCount() { return children.length; },
    get firstElementChild() { return children[0] || null; },
    style: {
      setProperty(k, v) { styleProps.set(k, String(v)); },
      getPropertyValue(k) { return styleProps.get(k) || ""; },
    },
    addEventListener(ev, fn) {
      if (!listeners.has(ev)) listeners.set(ev, []);
      listeners.get(ev).push(fn);
    },
    dispatchEvent(ev) {
      for (const fn of listeners.get(ev.type) || []) {
        fn(ev);
      }
    },
    appendChild(child) {
      children.push(child);
      return child;
    },
    removeChild(child) {
      const idx = children.indexOf(child);
      if (idx >= 0) children.splice(idx, 1);
      return child;
    },
    replaceChildren(...nodes) {
      children.length = 0;
      children.push(...nodes);
    },
    setAttribute(k, v) { attrs.set(k, String(v)); },
    getAttribute(k) { return attrs.get(k) ?? null; },
    removeAttribute(k) { attrs.delete(k); },
    focus() { el.focused = true; },
    blur() { el.focused = false; },
  };
  return el;
}

function bootCoreUi() {
  const ids = [
    "view-loading", "view-browser", "view-chat", "view-scoreboard",
    "view-creator", "view-shop", "modal-lock-confirm",
    "browser-search", "browser-profile-filter", "browser-refresh-btn",
    "browser-close-btn", "direct-connect-btn", "direct-connect-input",
    "browser-server-list", "chat-form", "chat-input", "chat-messages",
    "scoreboard-title", "scoreboard-count", "scoreboard-body",
    "cc-open-confirm-btn", "cc-confirm-cancel", "cc-confirm-lock",
    "shop-close-btn", "shop-save-btn", "cc-orbit-viewport", "shop-orbit-viewport",
  ];
  const byIdMap = new Map();
  for (const id of ids) {
    const cls = id.startsWith("view-") || id.startsWith("modal-") ? ["hidden"] : [];
    byIdMap.set(id, makeElement("div", id, cls));
  }
  const winListeners = new Map();
  const docListeners = new Map();
  const posted = [];
  const docEl = makeElement("html", "", []);

  const parentWin = {
    postMessage(envelope, origin) {
      posted.push({ envelope, origin });
    },
  };
  const win = {
    location: { origin: "https://americasm-nui.local" },
    parent: parentWin,
    addEventListener(ev, fn) {
      if (!winListeners.has(ev)) winListeners.set(ev, []);
      winListeners.get(ev).push(fn);
    },
    dispatch(ev, payload) {
      for (const fn of winListeners.get(ev) || []) fn(payload);
    },
  };
  const doc = {
    documentElement: docEl,
    getElementById(id) { return byIdMap.get(id) || null; },
    querySelectorAll() { return []; },
    createElement(tag) { return makeElement(tag, "", []); },
    addEventListener(ev, fn) {
      if (!docListeners.has(ev)) docListeners.set(ev, []);
      docListeners.get(ev).push(fn);
    },
  };

  vm.runInNewContext(appJs, { window: win, document: doc, console });
  for (const fn of docListeners.get("DOMContentLoaded") || []) fn();

  function sendHost(data) {
    win.dispatch("message", {
      origin: "https://americasm-nui.local",
      source: parentWin,
      data,
    });
  }

  return { byIdMap, win, docEl, posted, sendHost };
}

test("U03: style.css wraps unbroken long tokens in chat without gradients", () => {
  assert.match(styleCss, /\.chat-messages[\s\S]*overflow-wrap:\s*anywhere/i);
  assert.match(styleCss, /\.chat-line[\s\S]*overflow-wrap:\s*anywhere/i);
  assert.doesNotMatch(styleCss, /linear-gradient|radial-gradient/i);
});

test("U03: nui_bridge.lua wires single chat owner, chat:send callback, and focus release", () => {
  assert.match(bridgeLua, /RegisterNUICallback\s*\(\s*"chat:send"/);
  assert.match(bridgeLua, /chat_ui_owner/);
  assert.match(bridgeLua, /onResourceStop/);
});

test("U03: native chat owner hides core-ui chat controls and never traps focus", () => {
  const { byIdMap, posted, sendHost } = bootCoreUi();
  sendHost({ type: "chat:mode", owner: "native" });
  sendHost({ type: "chat:open" });

  assert.equal(byIdMap.get("view-chat").classList.contains("hidden"), true);
  assert.equal(byIdMap.get("chat-input").disabled, true);
  assert.ok(posted.some((p) => p.envelope.callback === "ui:close"));
});

test("U03: nui chat owner submits normalized text once, closes view, and restores input on blur", () => {
  const { byIdMap, win, posted, sendHost } = bootCoreUi();
  sendHost({ type: "chat:mode", owner: "nui" });
  sendHost({ type: "chat:open" });

  assert.equal(byIdMap.get("view-chat").classList.contains("hidden"), false);
  const input = byIdMap.get("chat-input");
  assert.equal(input.disabled, false);
  input.value = "  hello\r\nworld  ";

  let prevented = false;
  byIdMap.get("chat-form").dispatchEvent({
    type: "submit",
    preventDefault() { prevented = true; },
  });

  assert.equal(prevented, true);
  const sends = posted.filter((p) => p.envelope.callback === "chat:send");
  assert.equal(sends.length, 1);
  assert.equal(sends[0].envelope.payload.message, "hello world");
  assert.equal(byIdMap.get("view-chat").classList.contains("hidden"), true);

  // Reopen and lose window focus -> view closes and releases focus.
  posted.length = 0;
  sendHost({ type: "chat:open" });
  assert.equal(byIdMap.get("view-chat").classList.contains("hidden"), false);
  win.dispatch("blur", { type: "blur" });
  assert.equal(byIdMap.get("view-chat").classList.contains("hidden"), true);
  assert.ok(posted.some((p) => p.envelope.callback === "ui:close"));

  // Incoming chat message renders with .chat-line wrapper for long-token CSS.
  sendHost({ type: "chat:message", sender: "Alex", text: "https://example.invalid/" + "x".repeat(120) });
  const msgs = byIdMap.get("chat-messages");
  assert.equal(msgs.children.length, 1);
  assert.equal(msgs.children[0].className, "chat-line");
});

test("F06: blocks:state caches blocked peers before scoreboard opens and refreshes live", () => {
  const { byIdMap, sendHost } = bootCoreUi();

  // 1. blocks:state arrives BEFORE view-scoreboard is open (connect/roster/F8/Settings).
  sendHost({
    type: "blocks:state",
    entries: [
      { opaqueId: "blk:01", displayName: "Bob", channels: "voice", voice: true, text: false, onlinePlayerId: 2 },
    ],
  });

  // 2. Opening scoreboard later immediately reflects cached blocked state ("Unblock Voice", "Block Text").
  sendHost({
    type: "scoreboard:open",
    serverName: "Test",
    maxPlayers: 64,
    players: [
      { id: 1, name: "Alice", model: "mp_m", rttMs: 12, canBlock: false },
      { id: 2, name: "Bob", model: "mp_m", rttMs: 24, canBlock: true, voiceBlocked: false, textBlocked: false },
    ],
  });

  const tbody = byIdMap.get("scoreboard-body");
  assert.equal(tbody.children.length, 2);
  const bobActions = tbody.children[1].children[4];
  assert.equal(bobActions.children[0].textContent, "Unblock Voice");
  assert.equal(bobActions.children[1].textContent, "Block Text");

  // 3. Updated blocks:state while scoreboard is open flips buttons live (unblocked -> "Block Voice").
  sendHost({ type: "blocks:state", entries: [] });
  const updatedActions = tbody.children[1].children[4];
  assert.equal(updatedActions.children[0].textContent, "Block Voice");
  assert.equal(updatedActions.children[1].textContent, "Block Text");
});
