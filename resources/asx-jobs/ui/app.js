"use strict";

// Taxi meter HUD: renders server-authoritative state for both the driver and passengers.
// Driver controls are shown only when isDriver === true; every action is verified on the server.
(function () {
  const ORIGIN = "https://americasm-nui.local";
  const state = {
    visible: false,
    focused: false,
    meter: null,
    rates: null,
    canDrive: false,
    busy: false,
  };
  let reqId = 1;
  let toastTimer = 0;
  const $ = (id) => document.getElementById(id);
  const money = new Intl.NumberFormat("en-US", {
    style: "currency",
    currency: "USD",
    maximumFractionDigits: 0,
  });

  function post(callback, payload) {
    const envelope = { callback: callback, reqId: reqId++, payload: payload || {} };
    if (window.parent && window.parent !== window) {
      window.parent.postMessage(envelope, ORIGIN);
    } else if (window.chrome && window.chrome.webview) {
      window.chrome.webview.postMessage(JSON.stringify(envelope));
    }
  }

  function formatDistance(metres) {
    const m = Math.max(0, Number(metres) || 0);
    if (m >= 1000) {
      return (m / 1000).toFixed(2) + " km";
    }
    return Math.round(m) + " m";
  }

  function formatTime(seconds) {
    const total = Math.max(0, Math.floor(Number(seconds) || 0));
    const hrs = Math.floor(total / 3600);
    const mins = Math.floor((total % 3600) / 60);
    const secs = total % 60;
    const mm = String(mins).padStart(2, "0");
    const ss = String(secs).padStart(2, "0");
    return hrs > 0 ? hrs + ":" + mm + ":" + ss : mm + ":" + ss;
  }

  function formatRates(r) {
    if (!r) return "";
    const base = Math.round(Number(r.baseFare) || 0);
    const perM = Number(r.perMetre) || 0;
    const perMin = Math.round((Number(r.perSecond) || 0) * 60);
    return "$" + base + " base · $" + perM.toFixed(perM % 1 === 0 ? 0 : 1) + "/m · $" + perMin + "/min";
  }

  function showToast(text, good) {
    const node = $("toast");
    node.textContent = String(text);
    node.className = "toast " + (good ? "good" : "bad");
    clearTimeout(toastTimer);
    toastTimer = setTimeout(() => node.classList.add("hidden"), 2600);
  }

  function setBusy(on) {
    state.busy = on;
    document.querySelectorAll(".btn").forEach((b) => (b.disabled = on));
  }

  function act(action) {
    if (state.busy) return;
    setBusy(true);
    post(action, {});
    setTimeout(() => setBusy(false), 4000);
  }

  function render() {
    const hud = $("hud");
    if (!state.visible) {
      hud.classList.add("hidden");
      return;
    }
    hud.classList.remove("hidden");

    const m = state.meter;
    const isDriver = m ? m.isDriver === true : state.canDrive === true;
    const status = m ? m.status : "standby";
    const rates = m
      ? { baseFare: m.baseFare, perMetre: m.perMetre, perSecond: m.perSecond }
      : state.rates;

    const card = $("meter");
    card.classList.toggle("paused", status === "paused");
    card.classList.toggle("standby", status === "standby");

    const pill = $("status");
    if (status === "running") {
      pill.textContent = "Running";
      pill.className = "pill running";
    } else if (status === "paused") {
      pill.textContent = "Paused";
      pill.className = "pill paused";
    } else {
      pill.textContent = "Standby";
      pill.className = "pill";
    }

    $("close").classList.toggle("hidden", !state.focused);
    $("fare").textContent = money.format(m ? m.fare : 0);
    $("distance").textContent = formatDistance(m ? m.distance : 0);
    $("elapsed").textContent = formatTime(m ? m.elapsed : 0);

    const rateText = formatRates(rates);
    let sideText = "";
    if (m) {
      if (isDriver) {
        const count = Number(m.passengers) || 0;
        sideText = count === 1 ? "1 passenger" : count + " passengers";
      } else {
        sideText = m.driverName ? "Driver: " + m.driverName : "Passenger view";
      }
    }
    $("meta").textContent = sideText ? rateText + " · " + sideText : rateText;

    const controls = $("controls");
    controls.classList.toggle("hidden", !isDriver);
    if (isDriver) {
      $("btn-start").classList.toggle("hidden", status !== "standby");
      $("btn-pause").classList.toggle("hidden", status !== "running");
      $("btn-resume").classList.toggle("hidden", status !== "paused");
      $("btn-reset").classList.toggle("hidden", status === "standby");
      $("btn-stop").classList.toggle("hidden", status === "standby");
    }

    const footer = $("footer");
    if (isDriver) {
      footer.textContent = state.focused
        ? "Esc or F5 to return to driving"
        : "F5 for controls · /taximeter";
    } else {
      footer.textContent = "Passenger display · fare set by meter";
    }
  }

  function handle(msg) {
    if (!msg || typeof msg !== "object") return;
    const data = msg.data || {};
    if (msg.action === "sync") {
      state.visible = true;
      state.meter = data.meter || null;
      if (data.rates) state.rates = data.rates;
      if (typeof data.canDrive === "boolean") state.canDrive = data.canDrive;
      if (typeof data.focused === "boolean") state.focused = data.focused;
      setBusy(false);
      render();
    } else if (msg.action === "focus") {
      state.focused = data.focused === true;
      if (data.rates) state.rates = data.rates;
      if (typeof data.canDrive === "boolean") state.canDrive = data.canDrive;
      if (data.meter !== undefined) state.meter = data.meter;
      state.visible = state.focused || state.meter !== null;
      setBusy(false);
      render();
    } else if (msg.action === "hide") {
      state.visible = false;
      state.focused = false;
      state.meter = null;
      setBusy(false);
      render();
    } else if (msg.action === "result") {
      setBusy(false);
      if (data.meter !== undefined) {
        state.meter = data.meter;
      }
      if (!data.ok && data.error) {
        showToast(data.error, false);
      } else if (data.notice) {
        showToast(data.notice, true);
      }
      render();
    }
  }

  function closeFocus() {
    post("close", {});
    state.focused = false;
    if (!state.meter) state.visible = false;
    render();
  }

  document.addEventListener("DOMContentLoaded", () => {
    $("close").addEventListener("click", closeFocus);
    $("btn-start").addEventListener("click", () => act("start"));
    $("btn-pause").addEventListener("click", () => act("pause"));
    $("btn-resume").addEventListener("click", () => act("resume"));
    $("btn-reset").addEventListener("click", () => act("reset"));
    $("btn-stop").addEventListener("click", () => act("stop"));
  });

  document.addEventListener("keydown", (e) => {
    if ((e.key === "Escape" || e.key === "F5") && state.focused) {
      e.preventDefault();
      closeFocus();
    }
  });

  window.addEventListener("message", (event) => {
    if (event.origin !== window.location.origin && event.origin !== ORIGIN) return;
    if (event.source !== window.parent) return;
    handle(event.data);
  });
  if (window.chrome && window.chrome.webview) {
    window.chrome.webview.addEventListener("message", (event) => handle(event.data));
  }

  // Standalone browser preview (?preview, ?preview=paused, ?preview=passenger, ?preview=idle)
  const preview = /[?&]preview(=(\w+))?/.exec(window.location.search);
  if (preview) {
    document.addEventListener("DOMContentLoaded", () => {
      const mode = preview[2] || "running";
      if (mode === "idle") {
        handle({
          action: "focus",
          data: { focused: true, canDrive: true, meter: null, rates: { baseFare: 40, perMetre: 2, perSecond: 0.5 } },
        });
      } else {
        handle({
          action: "sync",
          data: {
            focused: mode !== "passenger",
            canDrive: mode !== "passenger",
            meter: {
              driver: 1,
              driverName: "Sam Mercer",
              status: mode === "paused" ? "paused" : "running",
              fare: 184,
              distance: 62.5,
              elapsed: 38,
              baseFare: 40,
              perMetre: 2,
              perSecond: 0.5,
              passengers: 1,
              isDriver: mode !== "passenger",
            },
          },
        });
      }
    });
  }
})();
