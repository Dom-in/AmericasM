"use strict";

// Shared vector item icon resolver for ASX screens.
// Resolves built-in item icon files under ui/icons/ using the canonical mapping
// sent from Lua (shared/items.lua), falling back to package.svg for unknown items.
(function (root) {
  const ORIGIN = "https://americasm-nui.local";
  const FALLBACK = "package.svg";
  const SAFE_FILE = /^[a-z0-9][a-z0-9_-]*\.svg$/;

  function detectBase() {
    let scriptUrl = "";
    try {
      if (typeof document !== "undefined" && document.currentScript && document.currentScript.src) {
        scriptUrl = document.currentScript.src;
      }
    } catch (_err) {
      scriptUrl = "";
    }
    if (scriptUrl && !scriptUrl.startsWith(ORIGIN + "/")) {
      try {
        return new URL("icons/", scriptUrl).href;
      } catch (_err) {
        // Fall through to canonical virtual host URL.
      }
    }
    return ORIGIN + "/asx-inventory/ui/icons/";
  }

  const builtinBase = detectBase();
  const itemIcons = Object.create(null);

  function cleanFile(value) {
    if (typeof value !== "string") return null;
    const name = value.trim().toLowerCase();
    return SAFE_FILE.test(name) ? name : null;
  }

  function setItems(map) {
    if (!map || typeof map !== "object") return;
    const keys = Object.keys(map);
    for (let i = 0; i < keys.length; i++) {
      const k = keys[i];
      const entry = map[k];
      const file = cleanFile(entry && typeof entry === "object" ? entry.icon : entry);
      if (file) {
        itemIcons[k] = file;
      }
    }
  }

  function resolveFile(itemName, explicitIcon) {
    const direct = cleanFile(explicitIcon);
    if (direct) return direct;
    if (typeof itemName === "string" && Object.prototype.hasOwnProperty.call(itemIcons, itemName)) {
      const mapped = cleanFile(itemIcons[itemName]);
      if (mapped) return mapped;
    }
    return FALLBACK;
  }

  function resolveUrl(file) {
    const safe = cleanFile(file) || FALLBACK;
    return builtinBase + safe;
  }

  function createIcon(itemName, explicitIcon, doc) {
    const d = doc || document;
    const file = resolveFile(itemName, explicitIcon);
    const node = d.createElement("span");
    node.className = "item-icon";
    node.setAttribute("aria-hidden", "true");
    node.style.setProperty("--icon-url", 'url("' + resolveUrl(file) + '")');
    node.dataset.icon = file;
    return node;
  }

  const api = Object.freeze({
    FALLBACK: FALLBACK,
    setItems: setItems,
    resolveFile: resolveFile,
    resolveUrl: resolveUrl,
    createIcon: createIcon,
  });

  if (typeof module !== "undefined" && module.exports) {
    module.exports = api;
  } else if (root) {
    root.ASXIcons = api;
  }
})(typeof window !== "undefined" ? window : globalThis);
