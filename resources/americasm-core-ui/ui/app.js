"use strict";

// Strict CSP-compliant AmericasM Core UI controller (zero inline scripts, zero eval, zero innerHTML).
(function () {
  const ORIGIN = "https://americasm-nui.local";
  let nextReqId = 1;
  const state = {
    activeView: "none",
    chatOwner: "native",
    characterLocked: false,
    activeShop: null, // { id, name, kind: "clothing" | "barber" }
    browserTab: "masterlist",
    servers: [],
    favorites: new Set(),
    orbitDragging: false,
    orbitLastX: 0,
    lastScoreboard: null,
    hasBlockState: false,
    blockStateByPid: new Map(),
  };

  function postNui(callbackName, payload) {
    const reqId = nextReqId++;
    const envelope = {
      callback: callbackName,
      reqId: reqId,
      payload: payload || {},
    };
    if (window.parent && window.parent !== window) {
      window.parent.postMessage(envelope, ORIGIN);
    } else if (window.chrome && window.chrome.webview && typeof window.chrome.webview.postMessage === "function") {
      window.chrome.webview.postMessage(JSON.stringify(envelope));
    }
  }

  function byId(id) {
    return document.getElementById(id);
  }

  function hideAllViews() {
    const ids = [
      "view-loading",
      "view-browser",
      "view-chat",
      "view-scoreboard",
      "view-creator",
      "view-shop",
      "modal-lock-confirm",
    ];
    for (const id of ids) {
      const el = byId(id);
      if (el) {
        el.classList.add("hidden");
      }
    }
    state.activeView = "none";
  }

  function showView(viewId) {
    hideAllViews();
    const el = byId(viewId);
    if (el) {
      el.classList.remove("hidden");
      state.activeView = viewId;
    }
  }

  function renderLoading(data) {
    showView("view-loading");
    byId("loading-server-name").textContent = String(data.serverName || "AmericasM Server");
    byId("loading-status").textContent = String(data.status || "Connecting...");
    const pct = Math.max(0, Math.min(100, Number(data.progress || 0)));
    byId("loading-progress-bar").style.width = pct + "%";
    const done = Number(data.assetsDone || 0);
    const total = Number(data.assetsTotal || 0);
    byId("loading-blake3-label").textContent = "BLAKE3 assets: " + done + " / " + total;
    byId("loading-ping-label").textContent = "RTT: " + Number(data.rttMs || 0) + " ms";

    const badge = byId("loading-profile-badge");
    const isStandard = String(data.profile || "").toLowerCase() === "standard";
    badge.textContent = isStandard ? "STANDARD · 32" : "HIGH · 64";
    badge.className = "badge " + (isStandard ? "badge-standard" : "badge-high");
  }

  function renderServerBrowser() {
    const list = byId("browser-server-list");
    list.replaceChildren();
    const query = (byId("browser-search").value || "").trim().toLowerCase();
    const profileFilter = byId("browser-profile-filter").value;

    const filtered = state.servers.filter(function (srv) {
      if (state.browserTab === "favorites" && !state.favorites.has(srv.endpoint)) {
        return false;
      }
      if (state.browserTab === "lan" && !srv.isLan) {
        return false;
      }
      if (state.browserTab === "history" && !srv.lastConnected) {
        return false;
      }
      if (profileFilter !== "all" && String(srv.profile || "").toLowerCase() !== profileFilter) {
        return false;
      }
      if (query && !String(srv.name || "").toLowerCase().includes(query) && !String(srv.endpoint || "").toLowerCase().includes(query)) {
        return false;
      }
      return true;
    });

    if (filtered.length === 0) {
      const empty = document.createElement("p");
      empty.className = "muted";
      empty.textContent = "No matching servers found.";
      list.appendChild(empty);
      return;
    }

    for (const srv of filtered) {
      const row = document.createElement("div");
      row.className = "server-row";

      const left = document.createElement("div");
      const title = document.createElement("strong");
      title.textContent = String(srv.name || srv.endpoint);
      const sub = document.createElement("p");
      sub.className = "muted";
      sub.textContent = String(srv.endpoint) + " · " + Number(srv.players || 0) + "/" + Number(srv.maxPlayers || 64) + " · " + Number(srv.pingMs || 0) + " ms";
      left.appendChild(title);
      left.appendChild(sub);

      const right = document.createElement("div");
      right.className = "row-actions";

      const badge = document.createElement("span");
      const isS = String(srv.profile || "").toLowerCase() === "standard";
      badge.className = "badge " + (isS ? "badge-standard" : "badge-high");
      badge.textContent = isS ? "Standard" : "High";

      const favBtn = document.createElement("button");
      favBtn.type = "button";
      favBtn.className = "btn btn-ghost";
      const isFav = state.favorites.has(srv.endpoint);
      favBtn.textContent = isFav ? "★" : "☆";
      favBtn.setAttribute("aria-pressed", isFav ? "true" : "false");
      favBtn.setAttribute("aria-label", (isFav ? "Remove from favorites: " : "Add to favorites: ") + String(srv.name || srv.endpoint));
      favBtn.title = isFav ? "Remove from favorites" : "Add to favorites";
      favBtn.addEventListener("click", function () {
        if (state.favorites.has(srv.endpoint)) {
          state.favorites.delete(srv.endpoint);
        } else {
          state.favorites.add(srv.endpoint);
        }
        postNui("browser:toggleFavorite", { endpoint: srv.endpoint, name: srv.name });
        renderServerBrowser();
      });

      const joinBtn = document.createElement("button");
      joinBtn.type = "button";
      joinBtn.className = "btn btn-primary";
      joinBtn.textContent = "Connect";
      joinBtn.addEventListener("click", function () {
        postNui("browser:connect", { endpoint: srv.endpoint });
      });

      right.appendChild(badge);
      right.appendChild(favBtn);
      right.appendChild(joinBtn);
      row.appendChild(left);
      row.appendChild(right);
      list.appendChild(row);
    }
  }

  function normalizeChatText(raw) {
    const cleaned = String(raw || "").replace(/[\x00-\x1f\x7f]+/g, " ").trim();
    if (!cleaned) {
      return "";
    }
    let bytes = 0;
    let out = "";
    for (const ch of cleaned) {
      const cp = ch.codePointAt(0);
      const len = cp <= 0x7f ? 1 : cp <= 0x7ff ? 2 : cp <= 0xffff ? 3 : 4;
      if (bytes + len > 256) {
        break;
      }
      bytes += len;
      out += ch;
    }
    return out;
  }

  function applyAccessibility(profile) {
    if (!profile || typeof profile !== "object") {
      return;
    }
    const root = document.documentElement;
    const rawScale = Number(profile.textScale);
    const scale = Number.isFinite(rawScale) ? Math.max(0.85, Math.min(1.5, rawScale)) : 1;
    const rawInset = Number(profile.safeAreaInsetPx);
    const inset = Number.isFinite(rawInset) ? Math.max(0, Math.min(64, Math.round(rawInset))) : 0;
    root.style.setProperty("--ui-text-scale", String(scale));
    root.style.setProperty("--ui-safe-inset", String(inset) + "px");
    if (profile.highContrast) {
      root.setAttribute("data-high-contrast", "true");
    } else {
      root.removeAttribute("data-high-contrast");
    }
    if (profile.reducedMotion) {
      root.setAttribute("data-reduced-motion", "true");
    } else {
      root.removeAttribute("data-reduced-motion");
    }
  }

  function applyChatOwner(owner) {
    const isNui = owner === "nui";
    state.chatOwner = isNui ? "nui" : "native";
    const input = byId("chat-input");
    if (input) {
      input.disabled = !isNui;
    }
    if (!isNui && state.activeView === "view-chat") {
      hideAllViews();
      postNui("ui:close", {});
    }
  }

  function appendChatMessage(sender, text) {
    const box = byId("chat-messages");
    const wasAtBottom = box.scrollHeight - box.scrollTop - box.clientHeight <= 24;
    const line = document.createElement("div");
    line.className = "chat-line";
    const who = document.createElement("strong");
    who.className = "chat-sender";
    who.textContent = String(sender || "Server") + ": ";
    const body = document.createElement("span");
    body.className = "chat-body";
    body.textContent = normalizeChatText(text);
    line.appendChild(who);
    line.appendChild(body);
    box.appendChild(line);
    while (box.childElementCount > 60) {
      box.removeChild(box.firstElementChild);
    }
    if (wasAtBottom) {
      box.scrollTop = box.scrollHeight;
    }
  }

  function renderScoreboard(data) {
    state.lastScoreboard = data;
    showView("view-scoreboard");
    byId("scoreboard-title").textContent = String(data.serverName || "AmericasM Server");
    const players = Array.isArray(data.players) ? data.players : [];
    byId("scoreboard-count").textContent = players.length + " / " + Number(data.maxPlayers || 64) + " players";
    const tbody = byId("scoreboard-body");
    tbody.replaceChildren();
    for (const p of players) {
      const tr = document.createElement("tr");
      for (const val of [p.id, p.name, p.model, String(p.rttMs || 0) + " ms"]) {
        const td = document.createElement("td");
        td.textContent = String(val);
        tr.appendChild(td);
      }
      const actionTd = document.createElement("td");
      actionTd.className = "row-actions";
      if (p.canBlock) {
        const cached = state.blockStateByPid.get(Number(p.id));
        const voiceBlocked = state.hasBlockState
          ? Boolean(cached && cached.voice)
          : Boolean(p.voiceBlocked);
        const textBlocked = state.hasBlockState
          ? Boolean(cached && cached.text)
          : Boolean(p.textBlocked);
        const voiceBtn = document.createElement("button");
        voiceBtn.type = "button";
        voiceBtn.className = voiceBlocked ? "btn btn-danger-flat" : "btn btn-ghost";
        voiceBtn.textContent = voiceBlocked ? "Unblock Voice" : "Block Voice";
        voiceBtn.addEventListener("click", function () {
          postNui("blocks:toggleVoice", { playerId: p.id });
        });
        const textBtn = document.createElement("button");
        textBtn.type = "button";
        textBtn.className = textBlocked ? "btn btn-danger-flat" : "btn btn-ghost";
        textBtn.textContent = textBlocked ? "Unblock Text" : "Block Text";
        textBtn.addEventListener("click", function () {
          postNui("blocks:toggleText", { playerId: p.id });
        });
        actionTd.appendChild(voiceBtn);
        actionTd.appendChild(textBtn);
      } else {
        const selfTag = document.createElement("span");
        selfTag.className = "muted";
        selfTag.textContent = "You";
        actionTd.appendChild(selfTag);
      }
      tr.appendChild(actionTd);
      tbody.appendChild(tr);
    }
  }

  function collectCreatorAppearance() {
    return {
      first_name: (byId("cc-first-name").value || "").trim(),
      last_name: (byId("cc-last-name").value || "").trim(),
      ped_model: byId("cc-ped-model").value,
      hair_style: Number(byId("cc-hair-style").value || 0),
      hair_color: Number(byId("cc-hair-color").value || 0),
      beard_style: Number(byId("cc-beard-style").value || 0),
      top_drawable: Number(byId("cc-top-drawable").value || 0),
      top_texture: Number(byId("cc-top-texture").value || 0),
      pants_drawable: Number(byId("cc-pants-drawable").value || 0),
      pants_texture: Number(byId("cc-pants-texture").value || 0),
      shoes_drawable: Number(byId("cc-shoes-drawable").value || 0),
      shoes_texture: Number(byId("cc-shoes-texture").value || 0),
      accessories_drawable: Number(byId("cc-acc-drawable").value || 0),
      accessories_texture: Number(byId("cc-acc-texture").value || 0),
    };
  }

  function openShopView(shop) {
    if (!shop || (shop.kind !== "clothing" && shop.kind !== "barber")) {
      return;
    }
    state.activeShop = shop;
    showView("view-shop");
    const isClothing = shop.kind === "clothing";
    byId("shop-kind-badge").textContent = isClothing ? "CLOTHING STORE" : "BARBER SHOP";
    byId("shop-title").textContent = String(shop.name || (isClothing ? "Clothing Store" : "Barber Shop"));
    byId("shop-subtitle").textContent = isClothing
      ? "Only clothing and accessories can be changed here."
      : "Only hair and beard can be changed at the barber shop.";
    byId("shop-clothing-fields").classList.toggle("hidden", !isClothing);
    byId("shop-barber-fields").classList.toggle("hidden", isClothing);
  }

  function wireCameraOrbit(viewportId) {
    const vp = byId(viewportId);
    if (!vp) {
      return;
    }
    vp.addEventListener("mousedown", function (e) {
      if (e.target !== vp) {
        return;
      }
      state.orbitDragging = true;
      state.orbitLastX = e.clientX;
    });
    window.addEventListener("mousemove", function (e) {
      if (!state.orbitDragging) {
        return;
      }
      const dx = e.clientX - state.orbitLastX;
      state.orbitLastX = e.clientX;
      if (dx !== 0) {
        postNui("camera:orbit", { deltaX: dx });
      }
    });
    window.addEventListener("mouseup", function () {
      state.orbitDragging = false;
    });
  }

  function wireControls() {
    // Browser tabs & filters
    document.querySelectorAll(".tab-btn").forEach(function (btn) {
      btn.addEventListener("click", function () {
        document.querySelectorAll(".tab-btn").forEach(function (b) {
          b.classList.remove("active");
        });
        btn.classList.add("active");
        state.browserTab = btn.dataset.tab || "masterlist";
        renderServerBrowser();
      });
    });
    byId("browser-search").addEventListener("input", renderServerBrowser);
    byId("browser-profile-filter").addEventListener("change", renderServerBrowser);
    byId("browser-refresh-btn").addEventListener("click", function () {
      postNui("browser:refresh", { tab: state.browserTab });
    });
    byId("browser-close-btn").addEventListener("click", function () {
      hideAllViews();
      postNui("ui:close", {});
    });
    byId("direct-connect-btn").addEventListener("click", function () {
      const ep = (byId("direct-connect-input").value || "").trim();
      if (ep) {
        postNui("browser:connect", { endpoint: ep });
      }
    });

    // Chat submit (single owner guard + normalized text + focus restore; blocks /appearance bypass too)
    byId("chat-form").addEventListener("submit", function (e) {
      e.preventDefault();
      const input = byId("chat-input");
      if (state.chatOwner !== "nui") {
        hideAllViews();
        postNui("ui:close", {});
        return;
      }
      const msg = normalizeChatText(input.value || "");
      input.value = "";
      if (!msg) {
        hideAllViews();
        postNui("ui:close", {});
        return;
      }
      if (msg.toLowerCase().startsWith("/appearance")) {
        appendChatMessage("System", "Appearance is RP-locked. Visit a Clothing Store or Barber Shop.");
        hideAllViews();
        postNui("ui:close", {});
        return;
      }
      hideAllViews();
      postNui("chat:send", { message: msg });
    });

    // Losing focus while chat is open closes the view and restores game input.
    window.addEventListener("blur", function () {
      if (state.activeView === "view-chat") {
        hideAllViews();
        postNui("ui:close", {});
      }
    });

    // Creator live preview + permanent-lock confirmation modal
    const creatorInputs = document.querySelectorAll("#view-creator input, #view-creator select");
    creatorInputs.forEach(function (inp) {
      inp.addEventListener("input", function () {
        postNui("character:preview", collectCreatorAppearance());
      });
    });
    byId("cc-open-confirm-btn").addEventListener("click", function () {
      const app = collectCreatorAppearance();
      if (!app.first_name || !app.last_name) {
        return;
      }
      byId("modal-lock-confirm").classList.remove("hidden");
    });
    byId("cc-confirm-cancel").addEventListener("click", function () {
      byId("modal-lock-confirm").classList.add("hidden");
    });
    byId("cc-confirm-lock").addEventListener("click", function () {
      byId("modal-lock-confirm").classList.add("hidden");
      postNui("character:create", collectCreatorAppearance());
    });

    // Shop save & close
    byId("shop-close-btn").addEventListener("click", function () {
      hideAllViews();
      postNui("ui:close", {});
    });
    byId("shop-save-btn").addEventListener("click", function () {
      if (!state.activeShop) {
        return;
      }
      if (state.activeShop.kind === "clothing") {
        postNui("shop:applyClothing", {
          shop_id: state.activeShop.id,
          top_drawable: Number(byId("shop-top-drawable").value || 0),
          top_texture: Number(byId("shop-top-texture").value || 0),
          pants_drawable: Number(byId("shop-pants-drawable").value || 0),
          pants_texture: Number(byId("shop-pants-texture").value || 0),
          shoes_drawable: Number(byId("shop-shoes-drawable").value || 0),
          shoes_texture: Number(byId("shop-shoes-texture").value || 0),
          accessories_drawable: Number(byId("shop-acc-drawable").value || 0),
          accessories_texture: Number(byId("shop-acc-texture").value || 0),
        });
      } else {
        postNui("shop:applyBarber", {
          shop_id: state.activeShop.id,
          hair_style: Number(byId("shop-hair-style").value || 0),
          hair_color: Number(byId("shop-hair-color").value || 0),
          beard_style: Number(byId("shop-beard-style").value || 0),
        });
      }
    });

    // Camera presets (Full Body / Upper Body / Face & Hair)
    document.querySelectorAll(".cam-btn").forEach(function (btn) {
      btn.addEventListener("click", function () {
        const parent = btn.parentElement;
        if (parent) {
          parent.querySelectorAll(".cam-btn").forEach(function (b) {
            b.classList.remove("active");
          });
        }
        btn.classList.add("active");
        postNui("camera:preset", { preset: btn.dataset.cam || "full" });
      });
    });

    wireCameraOrbit("cc-orbit-viewport");
    wireCameraOrbit("shop-orbit-viewport");

    window.addEventListener("keydown", function (e) {
      if (e.key === "Escape" && state.activeView !== "view-creator") {
        hideAllViews();
        postNui("ui:close", {});
      }
    });
  }

  function handleHostMessage(msg) {
    if (!msg || typeof msg !== "object") {
      return;
    }
    switch (msg.type) {
      case "loading":
        renderLoading(msg);
        break;
      case "browser:open":
        state.servers = Array.isArray(msg.servers) ? msg.servers : [];
        showView("view-browser");
        renderServerBrowser();
        break;
      case "ui:accessibility":
        applyAccessibility(msg);
        break;
      case "chat:mode":
        applyChatOwner(msg.owner);
        break;
      case "chat:open":
        if (msg.owner === "nui") {
          applyChatOwner("nui");
        }
        if (state.chatOwner !== "nui") {
          hideAllViews();
          postNui("ui:close", {});
          break;
        }
        showView("view-chat");
        byId("chat-input").focus();
        break;
      case "chat:message":
        if (state.chatOwner === "nui") {
          appendChatMessage(msg.sender, msg.text);
        }
        break;
      case "scoreboard:open":
        renderScoreboard(msg);
        break;
      case "blocks:state":
        state.hasBlockState = true;
        state.blockStateByPid = new Map();
        if (Array.isArray(msg.entries)) {
          for (const entry of msg.entries) {
            if (entry && entry.onlinePlayerId != null) {
              state.blockStateByPid.set(Number(entry.onlinePlayerId), {
                voice: Boolean(entry.voice),
                text: Boolean(entry.text),
              });
            }
          }
        }
        if (state.activeView === "view-scoreboard" && state.lastScoreboard) {
          renderScoreboard(state.lastScoreboard);
        }
        break;
      case "character:openCreator":
        if (!state.characterLocked) {
          showView("view-creator");
        }
        break;
      case "character:locked":
        state.characterLocked = true;
        if (state.activeView === "view-creator") {
          hideAllViews();
        }
        break;
      case "shop:open":
        openShopView(msg.shop);
        break;
      case "ui:close":
        hideAllViews();
        break;
      default:
        break;
    }
  }

  window.addEventListener("message", function (event) {
    if (event.origin !== window.location.origin && event.origin !== "https://americasm-nui.local") {
      return;
    }
    // Only the host shell (our parent) may drive this UI; sibling frames share our origin.
    if (event.source !== window.parent) {
      return;
    }
    handleHostMessage(event.data);
  });
  if (window.chrome && window.chrome.webview) {
    window.chrome.webview.addEventListener("message", function (event) {
      handleHostMessage(event.data);
    });
  }

  document.addEventListener("DOMContentLoaded", wireControls);
})();
