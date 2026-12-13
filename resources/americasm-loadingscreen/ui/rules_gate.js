"use strict";

// AmericasM Interactive Server Rules Gate NUI controller (F08).
// Strict CSP safe DOM APIs only (textContent, createElement, replaceChildren).
(function () {
  const ORIGIN = "https://americasm-nui.local";
  let nextReqId = 1;

  const state = {
    activePrompt: null,
    scrolledToBottom: false,
    submitting: false,
  };

  function byId(id) {
    return document.getElementById(id);
  }

  function el(tag, className, text) {
    const node = document.createElement(tag);
    if (className) {
      node.className = className;
    }
    if (text !== undefined && text !== null) {
      node.textContent = String(text);
    }
    return node;
  }

  function updateAcceptButton() {
    const acceptBtn = byId("rg-accept-btn");
    const checkbox = byId("rg-ack-checkbox");
    const scrollHint = byId("rg-scroll-hint");
    if (!acceptBtn || !checkbox) {
      return;
    }
    const prompt = state.activePrompt;
    const requireScroll = Boolean(prompt && prompt.require_scroll_to_bottom);
    const scrollSatisfied = !requireScroll || state.scrolledToBottom;

    if (scrollHint) {
      scrollHint.classList.toggle("hidden", scrollSatisfied);
    }
    acceptBtn.disabled =
      !prompt || state.submitting || !scrollSatisfied || !checkbox.checked;
  }

  function checkScrollCompletion() {
    const region = byId("rg-scroll-region");
    if (!region) {
      return;
    }
    const remaining = region.scrollHeight - region.scrollTop - region.clientHeight;
    if (remaining <= 8) {
      state.scrolledToBottom = true;
      updateAcceptButton();
    }
  }

  function renderDiff(prompt) {
    const diffSection = byId("rg-diff-section");
    const diffHeading = byId("rg-diff-heading");
    const diffList = byId("rg-diff-list");
    if (!diffSection || !diffHeading || !diffList) {
      return;
    }

    const diff = prompt && prompt.diff;
    if (!diff || typeof diff !== "object") {
      diffSection.classList.add("hidden");
      diffList.replaceChildren();
      return;
    }

    const added = Array.isArray(diff.added) ? diff.added : [];
    const modified = Array.isArray(diff.modified) ? diff.modified : [];
    const removed = Array.isArray(diff.removed) ? diff.removed : [];
    if (added.length === 0 && modified.length === 0 && removed.length === 0) {
      diffSection.classList.add("hidden");
      diffList.replaceChildren();
      return;
    }

    diffHeading.textContent =
      "What changed since v" +
      String(diff.from_version || 0) +
      " (now v" +
      String(diff.to_version || prompt.version) +
      ")";

    const frag = document.createDocumentFragment();

    added.forEach(function (rule) {
      const card = el("div", "rg-diff-item rg-diff-added");
      const head = el("div", "rg-diff-item-head");
      head.appendChild(el("span", "rg-badge rg-badge-ok", "ADDED"));
      head.appendChild(el("span", "", rule.title || rule.id));
      card.appendChild(head);
      card.appendChild(el("p", "rg-diff-new", rule.body || ""));
      frag.appendChild(card);
    });

    modified.forEach(function (mod) {
      const card = el("div", "rg-diff-item rg-diff-modified");
      const head = el("div", "rg-diff-item-head");
      head.appendChild(el("span", "rg-badge rg-badge-warn", "UPDATED"));
      head.appendChild(el("span", "", mod.new_title || mod.id));
      card.appendChild(head);
      if (mod.old_body !== mod.new_body) {
        card.appendChild(el("p", "rg-diff-old", "Previous: " + String(mod.old_body || "")));
        card.appendChild(el("p", "rg-diff-new", "Updated: " + String(mod.new_body || "")));
      } else if (mod.old_title !== mod.new_title) {
        card.appendChild(el("p", "rg-diff-old", "Previous title: " + String(mod.old_title || "")));
        card.appendChild(el("p", "rg-diff-new", "Updated title: " + String(mod.new_title || "")));
      }
      frag.appendChild(card);
    });

    removed.forEach(function (rule) {
      const card = el("div", "rg-diff-item rg-diff-removed");
      const head = el("div", "rg-diff-item-head");
      head.appendChild(el("span", "rg-badge rg-badge-danger", "REMOVED"));
      head.appendChild(el("span", "", rule.title || rule.id));
      card.appendChild(head);
      frag.appendChild(card);
    });

    diffList.replaceChildren(frag);
    diffSection.classList.remove("hidden");
  }

  function renderPrompt(prompt) {
    if (!prompt || typeof prompt !== "object") {
      return;
    }
    state.activePrompt = prompt;
    state.submitting = false;
    state.scrolledToBottom = !prompt.require_scroll_to_bottom;

    byId("rg-title").textContent = prompt.title || prompt.server_name || "Server Rules";
    byId("rg-subtitle").textContent =
      prompt.summary && String(prompt.summary).trim()
        ? String(prompt.summary).trim()
        : "Review and accept the current server rules before entering the world.";
    byId("rg-version-badge").textContent = "v" + String(prompt.version || 1);
    const shortHash = String(prompt.content_hash || "").slice(0, 12);
    byId("rg-hash-badge").textContent = shortHash ? "SHA " + shortHash : "";

    const staleBanner = byId("rg-stale-banner");
    if (prompt.stale_notice && String(prompt.stale_notice).trim()) {
      staleBanner.textContent = String(prompt.stale_notice).trim();
      staleBanner.classList.remove("hidden");
    } else {
      staleBanner.textContent = "";
      staleBanner.classList.add("hidden");
    }

    const errBanner = byId("rg-error-banner");
    errBanner.textContent = "";
    errBanner.classList.add("hidden");

    renderDiff(prompt);

    const rules = Array.isArray(prompt.rules) ? prompt.rules : [];
    byId("rg-count-badge").textContent =
      String(rules.length) + (rules.length === 1 ? " rule" : " rules");

    const rulesList = byId("rg-rules-list");
    const frag = document.createDocumentFragment();
    rules.forEach(function (rule, idx) {
      const li = el("li", "rg-rule-card");
      const head = el("div", "rg-rule-head");
      head.appendChild(
        el("div", "rg-rule-title", String(idx + 1) + ". " + String(rule.title || rule.id || "Rule"))
      );
      const tags = el("div", "rg-rule-tags");
      if (rule.category) {
        tags.appendChild(el("span", "rg-badge rg-badge-muted", String(rule.category).toUpperCase()));
      }
      if (rule.required !== false) {
        tags.appendChild(el("span", "rg-badge rg-badge-blue", "REQUIRED"));
      }
      head.appendChild(tags);
      li.appendChild(head);
      li.appendChild(el("p", "rg-rule-body", String(rule.body || "")));
      frag.appendChild(li);
    });
    rulesList.replaceChildren(frag);

    const checkbox = byId("rg-ack-checkbox");
    checkbox.checked = false;
    byId("rg-ack-text").textContent =
      "I have read and agree to follow these server rules (version v" +
      String(prompt.version || 1) +
      ").";

    byId("rg-decline-btn").disabled = false;
    byId("rg-root").classList.remove("hidden");

    const scrollRegion = byId("rg-scroll-region");
    if (scrollRegion) {
      scrollRegion.scrollTop = 0;
    }
    window.requestAnimationFrame(function () {
      checkScrollCompletion();
      updateAcceptButton();
    });
  }

  function postNuiCallback(name, payload) {
    const envelope = {
      callback: name,
      reqId: nextReqId++,
      payload: payload || {},
    };
    if (window.parent && window.parent !== window) {
      window.parent.postMessage(envelope, ORIGIN);
    } else if (
      window.chrome &&
      window.chrome.webview &&
      typeof window.chrome.webview.postMessage === "function"
    ) {
      window.chrome.webview.postMessage(JSON.stringify(envelope));
    }
  }

  function onAcceptClick() {
    if (!state.activePrompt || state.submitting) {
      return;
    }
    state.submitting = true;
    updateAcceptButton();
    byId("rg-decline-btn").disabled = true;

    postNuiCallback("rulesAccept", {
      version: state.activePrompt.version,
      content_hash: state.activePrompt.content_hash,
    });
  }

  function onDeclineClick() {
    if (!state.activePrompt || state.submitting) {
      return;
    }
    state.submitting = true;
    updateAcceptButton();
    byId("rg-decline-btn").disabled = true;

    const errBanner = byId("rg-error-banner");
    errBanner.textContent = "Server rules declined. Disconnecting from server...";
    errBanner.classList.remove("hidden");

    postNuiCallback("rulesDecline", {
      version: state.activePrompt.version,
    });
  }

  function handleStateUpdate(msg) {
    let parsed = msg;
    if (typeof msg.raw_json === "string" && msg.raw_json.trim().startsWith("{")) {
      try {
        const obj = JSON.parse(msg.raw_json);
        if (obj && typeof obj === "object" && !Array.isArray(obj)) {
          parsed = Object.assign({}, msg, obj);
        }
      } catch (_err) {
        // Keep msg fields as-is.
      }
    }
    const status = String(parsed.status || "");
    if (status === "accepted") {
      state.activePrompt = null;
      state.submitting = false;
      byId("rg-root").classList.add("hidden");
    } else if (status === "stale_version" && parsed.prompt) {
      renderPrompt(parsed.prompt);
    } else if (status === "declined") {
      state.submitting = true;
      const errBanner = byId("rg-error-banner");
      errBanner.textContent = String(parsed.reason || "Disconnected: Server rules declined.");
      errBanner.classList.remove("hidden");
      updateAcceptButton();
    } else if (status === "error") {
      state.submitting = false;
      const errBanner = byId("rg-error-banner");
      errBanner.textContent = String(parsed.error || "Could not submit server rules acceptance.");
      errBanner.classList.remove("hidden");
      byId("rg-decline-btn").disabled = false;
      updateAcceptButton();
    }
  }

  window.addEventListener("message", function (ev) {
    const data = ev && ev.data;
    if (!data || typeof data !== "object") {
      return;
    }
    if (data.type === "rules:prompt") {
      let promptObj = data.prompt;
      if (!promptObj && typeof data.raw_json === "string" && data.raw_json.trim()) {
        try {
          promptObj = JSON.parse(data.raw_json);
        } catch (_err) {
          return;
        }
      }
      renderPrompt(promptObj);
    } else if (data.type === "rules:state") {
      handleStateUpdate(data);
    }
  });

  document.addEventListener("DOMContentLoaded", function () {
    const scrollRegion = byId("rg-scroll-region");
    if (scrollRegion) {
      scrollRegion.addEventListener("scroll", checkScrollCompletion);
    }
    const checkbox = byId("rg-ack-checkbox");
    if (checkbox) {
      checkbox.addEventListener("change", updateAcceptButton);
    }
    const acceptBtn = byId("rg-accept-btn");
    if (acceptBtn) {
      acceptBtn.addEventListener("click", onAcceptClick);
    }
    const declineBtn = byId("rg-decline-btn");
    if (declineBtn) {
      declineBtn.addEventListener("click", onDeclineClick);
    }
  });
})();
