"use strict";

// In-Car Radio Wheel NUI (Q while in a vehicle): hold Q, point at a station, release Q to tune;
// or tap Q and click / press 1-8 / scroll. Centre hub turns car radio OFF. No inline scripts,
// no eval, no innerHTML; messages accepted only from the host shell.
(function () {
  const ORIGIN = "https://americasm-nui.local";
  const SVG_NS = byId("rw-svg").namespaceURI;
  const MAX_SLOTS = 8;
  const SIZE = 520;
  const C = SIZE / 2;
  const R_OUT = 250;
  const R_IN = 96;
  const HUB_RADIUS = R_IN;
  const TAP_MS = 220;
  const DEAD_ZONE = 24;

  let nextReqId = 1;
  let open = false;
  let openedAt = 0;
  let currentSeq = 0;
  let slices = [];
  let active = null; // a slice, "hub", or null
  let currentStation = "off";
  let voiceFreq = 0;

  function byId(id) {
    return document.getElementById(id);
  }

  function svg(tag, attrs) {
    const el = document.createElementNS(SVG_NS, tag);
    Object.keys(attrs || {}).forEach(function (k) {
      el.setAttribute(k, String(attrs[k]));
    });
    return el;
  }

  function postNui(callbackName, payload) {
    const envelope = { callback: callbackName, reqId: nextReqId++, payload: payload || {} };
    if (window.parent && window.parent !== window) {
      window.parent.postMessage(envelope, ORIGIN);
    } else if (window.chrome && window.chrome.webview && typeof window.chrome.webview.postMessage === "function") {
      window.chrome.webview.postMessage(JSON.stringify(envelope));
    }
  }

  function polar(r, a) {
    return [C + Math.cos(a) * r, C + Math.sin(a) * r];
  }

  function slicePath(a0, a1) {
    const gap = 0.014;
    const s = a0 + gap;
    const e = a1 - gap;
    const rIn = R_IN + 6;
    const p1 = polar(R_OUT, s);
    const p2 = polar(R_OUT, e);
    const p3 = polar(rIn, e);
    const p4 = polar(rIn, s);
    const large = e - s > Math.PI ? 1 : 0;
    return [
      "M", p1[0].toFixed(1), p1[1].toFixed(1),
      "A", R_OUT, R_OUT, 0, large, 1, p2[0].toFixed(1), p2[1].toFixed(1),
      "L", p3[0].toFixed(1), p3[1].toFixed(1),
      "A", rIn, rIn, 0, large, 0, p4[0].toFixed(1), p4[1].toFixed(1),
      "Z",
    ].join(" ");
  }

  function setCentre(freq, label, hint) {
    byId("rw-hub-freq").textContent = String(freq || "OFF");
    byId("rw-hub-label").textContent = String(label || "Radio OFF");
    byId("rw-hub-hint").textContent = String(hint || "");
  }

  function defaultCentre() {
    const tuned = slices.find(function (s) { return s.entry.id === currentStation; });
    if (tuned) {
      setCentre(tuned.entry.freq || "FM", tuned.entry.label, tuned.entry.genre || "tuned");
    } else {
      setCentre("OFF", "Radio OFF", voiceFreq > 0 ? ("Comms CH " + voiceFreq) : "silence");
    }
  }

  function setActive(next) {
    if (active === next) {
      return;
    }
    if (active && active !== "hub") {
      active.g.classList.remove("active");
    }
    byId("rw-hub").classList.toggle("active", next === "hub");
    active = next;
    if (!next) {
      defaultCentre();
    } else if (next === "hub") {
      setCentre("OFF", "Radio OFF", "turn off");
    } else {
      next.g.classList.add("active");
      const freqText = next.entry.id === "comms_radio"
        ? (voiceFreq > 0 ? ("CH " + voiceFreq) : "COMMS")
        : String(next.entry.freq || "FM");
      setCentre(freqText, next.entry.label, next.entry.genre || "");
    }
  }

  function pick(target) {
    if (!target) {
      return false;
    }
    const id = target === "hub" ? "off" : target.entry.id;
    open = false;
    postNui("carRadioPick", { id: id, seq: currentSeq });
    return true;
  }

  function buildSlices(stations) {
    const layer = byId("rw-slices");
    while (layer.firstChild) {
      layer.removeChild(layer.firstChild);
    }
    slices = [];
    const list = Array.isArray(stations) ? stations.slice(0, MAX_SLOTS) : [];
    const n = Math.max(list.length, 4);
    const step = (Math.PI * 2) / n;
    for (let i = 0; i < n; i++) {
      const mid = -Math.PI / 2 + i * step;
      const entry = list[i] && typeof list[i].id === "string" ? list[i] : null;
      const isTuned = entry && entry.id === currentStation;
      const g = svg("g", { class: "slice" + (isTuned ? " tuned" : "") });
      g.appendChild(svg("path", { class: "slice-bg", d: slicePath(mid - step / 2, mid + step / 2) }));
      if (entry) {
        const at = polar((R_OUT + R_IN) / 2 + 4, mid);
        const freqLabel = entry.id === "comms_radio"
          ? (voiceFreq > 0 ? ("CH " + voiceFreq) : "CH")
          : String(entry.freq || "FM");
        const freqEl = svg("text", { class: "slice-freq", x: at[0].toFixed(1), y: (at[1] - 12).toFixed(1) });
        freqEl.textContent = freqLabel;
        g.appendChild(freqEl);

        const nameEl = svg("text", { class: "slice-name", x: at[0].toFixed(1), y: (at[1] + 8).toFixed(1) });
        nameEl.textContent = String(entry.label || entry.id);
        g.appendChild(nameEl);

        const genreEl = svg("text", { class: "slice-genre", x: at[0].toFixed(1), y: (at[1] + 24).toFixed(1) });
        genreEl.textContent = String(entry.genre || "");
        g.appendChild(genreEl);

        if (i < 8) {
          const num = polar(R_OUT - 14, mid);
          const idxEl = svg("text", { class: "slice-index", x: num[0].toFixed(1), y: (num[1] + 4).toFixed(1) });
          idxEl.textContent = String(i + 1);
          g.appendChild(idxEl);
        }

        const slice = { g: g, entry: entry, angle: mid, index: i };
        g.addEventListener("click", function (ev) {
          ev.stopPropagation();
          pick(slice);
        });
        slices.push(slice);
      }
      layer.appendChild(g);
    }
  }

  function sliceToward(x, y) {
    const rect = byId("rw-svg").getBoundingClientRect();
    const k = SIZE / (rect.width || SIZE);
    const dx = (x - rect.left) * k - C;
    const dy = (y - rect.top) * k - C;
    const dist = Math.hypot(dx, dy);
    if (dist < DEAD_ZONE) {
      return active;
    }
    if (dist < HUB_RADIUS) {
      return "hub";
    }
    const a = Math.atan2(dy, dx);
    let best = null;
    let bestDiff = Infinity;
    slices.forEach(function (s) {
      let d = Math.abs(a - s.angle) % (Math.PI * 2);
      d = Math.min(d, Math.PI * 2 - d);
      if (d < bestDiff) {
        bestDiff = d;
        best = s;
      }
    });
    const n = Math.max(slices.length, 4);
    return bestDiff <= Math.PI / n + 0.01 ? best : null;
  }

  function show(msg) {
    open = true;
    openedAt = Date.now();
    currentSeq = typeof msg.seq === "number" ? msg.seq : currentSeq + 1;
    currentStation = typeof msg.activeStation === "string" ? msg.activeStation : "off";
    voiceFreq = typeof msg.voiceFreq === "number" ? msg.voiceFreq : 0;

    const back = byId("rw-backdrop");
    back.classList.remove("hidden");
    back.classList.remove("shown");
    void back.offsetWidth;
    back.classList.add("shown");

    byId("rw-hub").classList.toggle("tuned", currentStation === "off");
    buildSlices(msg.stations);
    active = null;
    byId("rw-hub").classList.remove("active");
    defaultCentre();

    const seq = currentSeq;
    const ackRendered = function () {
      if (open && currentSeq === seq) {
        postNui("carRadioRendered", { seq: seq, ts: Date.now() });
      }
    };
    if (typeof window.requestAnimationFrame === "function") {
      window.requestAnimationFrame(ackRendered);
    } else {
      setTimeout(ackRendered, 0);
    }
  }

  function hide() {
    open = false;
    active = null;
    byId("rw-hub").classList.remove("active");
    const back = byId("rw-backdrop");
    back.classList.remove("shown");
    back.classList.add("hidden");
  }

  function released() {
    if (!open) {
      return;
    }
    if (active) {
      pick(active);
    } else if (Date.now() - openedAt > TAP_MS) {
      open = false;
      postNui("carRadioClose", { seq: currentSeq });
    }
  }

  function cycle(dir) {
    if (!slices.length) {
      return;
    }
    const i = active && active !== "hub" ? slices.indexOf(active) : -1;
    const next = i < 0 ? (dir > 0 ? 0 : slices.length - 1) : (i + dir + slices.length) % slices.length;
    setActive(slices[next]);
  }

  function handleMessage(msg) {
    if (!msg || typeof msg !== "object") {
      return;
    }
    if (msg.action === "carRadioOpen") {
      show(msg);
    } else if (msg.action === "carRadioClose") {
      if (typeof msg.seq === "number" && msg.seq < currentSeq) {
        return;
      }
      hide();
    } else if (msg.action === "carRadioRelease") {
      if (typeof msg.seq === "number" && msg.seq !== currentSeq) {
        return;
      }
      released();
    }
  }

  function wire() {
    byId("rw-hub").addEventListener("click", function (ev) {
      ev.stopPropagation();
      pick("hub");
    });
    byId("rw-backdrop").addEventListener("mousemove", function (ev) {
      if (open) {
        setActive(sliceToward(ev.clientX, ev.clientY));
      }
    });
    byId("rw-backdrop").addEventListener("wheel", function (ev) {
      if (open) {
        ev.preventDefault();
        cycle(ev.deltaY > 0 ? 1 : -1);
      }
    }, { passive: false });
    byId("rw-backdrop").addEventListener("click", function () {
      if (!open) {
        return;
      }
      if (!pick(active)) {
        open = false;
        postNui("carRadioClose", { seq: currentSeq });
      }
    });
    byId("rw-backdrop").addEventListener("contextmenu", function (ev) {
      if (!open) {
        return;
      }
      ev.preventDefault();
      open = false;
      postNui("carRadioClose", { seq: currentSeq });
    });
    document.addEventListener("keydown", function (ev) {
      if (!open) {
        return;
      }
      const keyLower = typeof ev.key === "string" ? ev.key.toLowerCase() : "";
      if (keyLower === "q") {
        ev.preventDefault();
        if (!ev.repeat && Date.now() - openedAt > TAP_MS) {
          if (!pick(active)) {
            open = false;
            postNui("carRadioClose", { seq: currentSeq });
          }
        }
        return;
      }
      if (ev.key === "Escape" || ev.key === "Backspace") {
        ev.preventDefault();
        open = false;
        postNui("carRadioClose", { seq: currentSeq });
        return;
      }
      if (ev.key === "Enter") {
        ev.preventDefault();
        pick(active);
        return;
      }
      if (ev.key === "ArrowRight" || ev.key === "ArrowDown") {
        cycle(1);
        return;
      }
      if (ev.key === "ArrowLeft" || ev.key === "ArrowUp") {
        cycle(-1);
        return;
      }
      const num = Number(ev.key);
      if (Number.isInteger(num) && num >= 1 && num <= MAX_SLOTS) {
        pick(slices.find(function (s) { return s.index === num - 1; }) || null);
      }
    });
    document.addEventListener("keyup", function (ev) {
      if (typeof ev.key === "string" && ev.key.toLowerCase() === "q") {
        ev.preventDefault();
        released();
      }
    });
    postNui("carRadioReady", { ts: Date.now() });
  }

  window.addEventListener("message", function (event) {
    if (event.origin !== window.location.origin && event.origin !== ORIGIN) {
      return;
    }
    if (event.source !== window.parent) {
      return;
    }
    handleMessage(event.data);
  });
  if (window.chrome && window.chrome.webview) {
    window.chrome.webview.addEventListener("message", function (event) {
      handleMessage(event.data);
    });
  }

  document.addEventListener("DOMContentLoaded", wire);
})();
