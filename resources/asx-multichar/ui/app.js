"use strict";
const BUSY = "The server is busy. Try again in a moment.";

// Character selection. Builds DOM nodes directly (no innerHTML) and only posts intents.
(function () {
  const ORIGIN = "https://americasm-nui.local";
  const state = { list: null, index: 0, busy: false, deleting: null };
  let reqId = 1;
  let toastTimer = 0;

  const $ = (id) => document.getElementById(id);

  function post(callback, payload) {
    const envelope = { callback: callback, reqId: reqId++, payload: payload || {} };
    if (window.parent && window.parent !== window) {
      window.parent.postMessage(envelope, ORIGIN);
    } else if (window.chrome && window.chrome.webview) {
      window.chrome.webview.postMessage(JSON.stringify(envelope));
    }
  }

  function el(tag, cls, text) {
    const node = document.createElement(tag);
    if (cls) node.className = cls;
    if (text !== undefined) node.textContent = String(text);
    return node;
  }

  const money = new Intl.NumberFormat("en-US", { style: "currency", currency: "USD", maximumFractionDigits: 0 });

  function playtime(seconds) {
    const m = Math.floor((Number(seconds) || 0) / 60);
    if (m < 60) return m + "m";
    return Math.floor(m / 60) + "h " + (m % 60) + "m";
  }

  function ago(unix) {
    const s = Math.max(0, Date.now() / 1000 - (Number(unix) || 0));
    if (s < 3600) return "Just now";
    if (s < 86400) return Math.floor(s / 3600) + "h ago";
    const d = Math.floor(s / 86400);
    return d === 1 ? "Yesterday" : d + " days ago";
  }

  function toast(text, kind) {
    const t = $("toast");
    t.textContent = text;
    t.className = "toast" + (kind === "info" ? " info" : "");
    clearTimeout(toastTimer);
    toastTimer = setTimeout(() => t.classList.add("hidden"), 4200);
  }

  function slots() {
    const list = state.list || { maxSlots: 0, characters: [] };
    const bySlot = {};
    // An empty Lua table arrives as {} rather than [], so a new player's list is not an array.
    const raw = list.characters;
    const chars = Array.isArray(raw) ? raw : raw && typeof raw === "object" ? Object.values(raw) : [];
    chars.forEach((c) => { if (c && typeof c === "object") bySlot[c.slot] = c; });
    const out = [];
    for (let i = 1; i <= (list.maxSlots || 0); i++) out.push({ slot: i, character: bySlot[i] || null });
    return out;
  }

  function stat(label, value, cls) {
    const box = el("div");
    box.appendChild(el("div", "stat-label", label));
    box.appendChild(el("div", "stat-value" + (cls ? " " + cls : ""), value));
    return box;
  }

  function characterCard(entry, i) {
    const c = entry.character;
    const card = el("article", "card");
    card.appendChild(el("span", "slot-tag", "SLOT " + entry.slot));
    card.appendChild(el("div", "avatar", (c.firstname[0] || "") + (c.lastname[0] || "")));
    card.appendChild(el("div", "name", c.firstname + " " + c.lastname));
    card.appendChild(el("div", "job", c.grade && c.grade !== c.job ? c.grade + " · " + c.job : c.job));
    const stats = el("div", "stats");
    stats.appendChild(stat("Cash", money.format(c.cash || 0), "money"));
    stats.appendChild(stat("Bank", money.format(c.bank || 0), "money"));
    stats.appendChild(stat("Played", playtime(c.playtime)));
    stats.appendChild(stat("Last seen", ago(c.lastPlayed)));
    const where = stat("Last place", c.place || (c.hasPosition ? "Out of town" : "Not played yet"));
    where.className = "stat-wide";
    stats.appendChild(where);
    card.appendChild(stats);
    const actions = el("div", "actions");
    const play = el("button", "btn btn-primary", "Play");
    play.type = "button";
    play.addEventListener("click", (e) => { e.stopPropagation(); choose(i); });
    const del = el("button", "btn btn-ghost btn-icon", "✕");
    del.type = "button";
    del.title = "Delete character";
    del.setAttribute("aria-label", "Delete " + c.firstname + " " + c.lastname);
    del.addEventListener("click", (e) => { e.stopPropagation(); askDelete(c); });
    actions.appendChild(play);
    actions.appendChild(del);
    card.appendChild(actions);
    return card;
  }

  function emptyCard(entry) {
    const card = el("article", "card empty");
    card.appendChild(el("div", "plus", "+"));
    card.appendChild(el("div", "empty-title", "New character"));
    card.appendChild(el("div", "empty-text", "Slot " + entry.slot + " is free"));
    return card;
  }

  function render() {
    const root = $("cards");
    root.replaceChildren();
    const list = state.list;
    if (list && list.error) {
      $("subtitle").textContent = list.error;
      return;
    }
    const entries = slots();
    const used = entries.filter((e) => e.character).length;
    $("subtitle").textContent = used + " of " + entries.length + " slots in use";
    state.index = Math.min(state.index, Math.max(0, entries.length - 1));
    entries.forEach((entry, i) => {
      const card = entry.character ? characterCard(entry, i) : emptyCard(entry);
      card.tabIndex = 0;
      card.setAttribute("role", "option");
      card.style.animationDelay = i * 50 + "ms";
      if (i === state.index) {
        card.classList.add("selected");
        card.setAttribute("aria-selected", "true");
      }
      card.addEventListener("click", () => {
        if (state.index === i || !entry.character) choose(i);
        else { state.index = i; render(); }
      });
      root.appendChild(card);
    });
  }

  function choose(i) {
    const entry = slots()[i];
    if (!entry || state.busy) return;
    state.index = i;
    if (!entry.character) {
      post("create", { slot: entry.slot });
      return;
    }
    state.busy = true;
    const btn = document.querySelectorAll(".card")[i].querySelector(".btn-primary");
    if (btn) { btn.disabled = true; btn.textContent = "Loading…"; }
    post("select", { citizenid: entry.character.citizenid });
  }

  function askDelete(c) {
    if (state.busy) return;
    const full = c.firstname + " " + c.lastname;
    state.deleting = { citizenid: c.citizenid, name: full };
    $("modal-title").textContent = "Delete " + full + "?";
    $("modal-label").textContent = "Type " + full + " to confirm";
    $("modal-input").value = "";
    $("modal-confirm").disabled = true;
    $("modal").classList.remove("hidden");
    setTimeout(() => $("modal-input").focus(), 30);
  }

  function closeModal() {
    state.deleting = null;
    $("modal").classList.add("hidden");
  }

  function confirmDelete() {
    const d = state.deleting;
    if (!d || state.busy) return;
    state.busy = true;
    $("modal-confirm").disabled = true;
    $("modal-confirm").textContent = "Deleting…";
    post("delete", { citizenid: d.citizenid, name: $("modal-input").value });
  }

  function onResult(res) {
    const wasDeleting = state.deleting;
    state.busy = false;
    $("modal-confirm").textContent = "Delete forever";
    if (!res || !res.ok) {
      toast(res && res.error === "busy" ? BUSY : (res && res.error) || "Something went wrong");
      if (wasDeleting) $("modal-confirm").disabled = false;
      render();
      return;
    }
    if (wasDeleting) {
      closeModal();
      toast(wasDeleting.name + " was deleted", "info");
      if (res.list) state.list = res.list;
      render();
    }
  }

  function handle(msg) {
    if (!msg || typeof msg !== "object") return;
    const data = msg.data || {};
    if (msg.action === "open") {
      state.list = data;
      state.busy = false;
      closeModal();
      $("screen").classList.remove("hidden");
      render();
    } else if (msg.action === "close") {
      closeModal();
      $("screen").classList.add("hidden");
    } else if (msg.action === "result") {
      onResult(data);
    }
  }

  document.addEventListener("keydown", (e) => {
    if ($("screen").classList.contains("hidden")) return;
    if (state.deleting) {
      if (e.key === "Escape") closeModal();
      else if (e.key === "Enter" && !$("modal-confirm").disabled) confirmDelete();
      return;
    }
    const count = slots().length;
    if (e.key === "ArrowRight" && count) { state.index = (state.index + 1) % count; render(); }
    else if (e.key === "ArrowLeft" && count) { state.index = (state.index - 1 + count) % count; render(); }
    else if (e.key === "Enter") choose(state.index);
    else if (e.key === "Delete") {
      const entry = slots()[state.index];
      if (entry && entry.character) askDelete(entry.character);
    }
  });

  document.addEventListener("DOMContentLoaded", () => {
    $("modal-input").addEventListener("input", () => {
      const d = state.deleting;
      $("modal-confirm").disabled = !d || $("modal-input").value.trim().toLowerCase() !== d.name.toLowerCase();
    });
    $("modal-cancel").addEventListener("click", closeModal);
    $("modal-confirm").addEventListener("click", confirmDelete);
  });

  window.addEventListener("message", (event) => {
    if (event.origin !== window.location.origin && event.origin !== ORIGIN) return;
    if (event.source !== window.parent) return;
    handle(event.data);
  });
  if (window.chrome && window.chrome.webview) {
    window.chrome.webview.addEventListener("message", (event) => handle(event.data));
  }

  // Preview outside the game: open the file with ?preview to see sample cards.
  if (/[?&]preview/.test(window.location.search)) {
    const now = Date.now() / 1000;
    handle({ action: "open", data: { maxSlots: 4, characters: [
      { citizenid: "A", slot: 1, firstname: "Alice", lastname: "Moreau", job: "Police", grade: "Sergeant", cash: 1240, bank: 48210, playtime: 152400, lastPlayed: now - 7200, place: "Harbor Medical" },
      { citizenid: "B", slot: 2, firstname: "Marcus", lastname: "Hale", job: "Unemployed", grade: "Unemployed", cash: 500, bank: 5000, playtime: 2280, lastPlayed: now - 260000, hasPosition: true },
    ] } });
  }
})();
