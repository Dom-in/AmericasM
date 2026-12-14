/*
 * Per-server UI theme for every AmericasM web UI. The client sends {type: "ui:theme"} built from
 * the server's `ui_brand`, `ui_radius` and `ui_font` ConVars; this file turns it into the shared
 * CSS variables (--brand*, --radius*, --font-sans, and the loading screen's --ls-accent).
 * Include it with:
 *   <script src="https://americasm-nui.local/americasm-lib/ui/theme.js"></script>
 */
(function () {
  "use strict";
  var ORIGIN = "https://americasm-nui.local";
  var DEFAULT_FONT = '"Inter", "Segoe UI Variable Text", "Segoe UI", system-ui, sans-serif';

  function hexToRgb(hex) {
    var m = /^#([0-9a-f]{6})$/i.exec(hex || "");
    if (!m) return null;
    var v = parseInt(m[1], 16);
    return [(v >> 16) & 255, (v >> 8) & 255, v & 255];
  }

  // Lighter or darker shade of `rgb` by `k` (positive mixes toward white, negative toward black).
  function shade(rgb, k) {
    var t = k > 0 ? 255 : 0;
    var a = Math.abs(k);
    var c = rgb.map(function (v) { return Math.round(v + (t - v) * a); });
    return "#" + c.map(function (v) { return ("0" + v.toString(16)).slice(-2); }).join("").toUpperCase();
  }

  function apply(theme) {
    var root = document.documentElement.style;
    var rgb = hexToRgb(theme.brand);
    if (rgb) {
      root.setProperty("--brand", theme.brand);
      root.setProperty("--brand-hi", shade(rgb, 0.14));
      root.setProperty("--brand-deep", shade(rgb, -0.25));
      root.setProperty("--brand-soft", "rgba(" + rgb.join(", ") + ", 0.16)");
      root.setProperty("--ls-accent", theme.brand);
    }
    var r = Number(theme.radius);
    if (Number.isFinite(r) && r >= 0 && r <= 24) {
      root.setProperty("--radius", (r / 16) + "rem");
      root.setProperty("--radius-sm", (r * 0.63 / 16).toFixed(3) + "rem");
    }
    var font = typeof theme.font === "string" && /^[A-Za-z0-9 -]{1,48}$/.test(theme.font) ? theme.font : "";
    root.setProperty("--font-sans", font ? '"' + font + '", ' + DEFAULT_FONT : DEFAULT_FONT);
  }

  function onData(data) {
    if (data && typeof data === "object" && data.type === "ui:theme") {
      apply(data);
    }
  }

  window.addEventListener("message", function (event) {
    if (event.source !== window.parent) return;
    if (event.origin !== window.location.origin && event.origin !== ORIGIN) return;
    onData(event.data);
  });
  if (window.chrome && window.chrome.webview) {
    window.chrome.webview.addEventListener("message", function (event) {
      onData(event.data);
    });
  }
})();
