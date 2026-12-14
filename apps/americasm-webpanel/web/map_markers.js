"use strict";

// AmericasM Map Markers UI Controller (`GET /map_markers.js`).
// Strict CSP (`default-src 'self'`): safe DOM construction via createElement, textContent, and replaceChildren only.
(function () {
  const ROLE_RANK = {
    viewer: 1,
    moderator: 2,
    admin: 3,
    superadmin: 4,
  };

  const state = {
    role: "viewer",
    username: "",
    markers: [],
    players: [],
    search: "",
    sourceFilter: "all",
    editingId: null,
    pendingDeleteMarker: null,
    loading: false,
  };

  function el(tag, className, text) {
    const node = document.createElement(tag);
    if (className) node.className = className;
    if (text !== undefined && text !== null) node.textContent = String(text);
    return node;
  }

  function createSvgIcon(pathD) {
    const ns = "http://www.w3.org/2000/svg";
    const svg = document.createElementNS(ns, "svg");
    svg.setAttribute("viewBox", "0 0 24 24");
    svg.setAttribute("aria-hidden", "true");
    const path = document.createElementNS(ns, "path");
    path.setAttribute("d", pathD);
    svg.appendChild(path);
    return svg;
  }

  function roleAllowsAdmin() {
    return (ROLE_RANK[state.role] || 0) >= ROLE_RANK.admin;
  }

  function showToast(message, isError) {
    const toast = document.getElementById("toast");
    if (!toast) return;
    toast.textContent = String(message);
    toast.className = isError ? "toast err" : "toast ok";
    window.clearTimeout(toast._mmTimer);
    toast._mmTimer = window.setTimeout(function () {
      toast.classList.add("hidden");
    }, 4500);
  }

  function extractErrorText(data, fallback) {
    if (data && typeof data === "object") {
      if (typeof data.error === "string" && data.error.trim()) {
        return data.error.trim();
      }
      if (typeof data.detail === "string" && data.detail.trim()) {
        return data.detail.trim();
      }
    }
    return fallback;
  }

  async function apiFetch(path, options) {
    const opts = Object.assign(
      {
        credentials: "same-origin",
        headers: {},
      },
      options || {}
    );
    if (opts.body && typeof opts.body !== "string") {
      opts.headers["Content-Type"] = "application/json";
      opts.body = JSON.stringify(opts.body);
    } else if (opts.method && opts.method !== "GET" && opts.method !== "HEAD") {
      opts.headers["Content-Type"] = "application/json";
    }
    try {
      const resp = await fetch(path, opts);
      let data = null;
      try {
        data = await resp.json();
      } catch (_e) {
        data = null;
      }
      return { ok: resp.ok, status: resp.status, data: data };
    } catch (_err) {
      return {
        ok: false,
        status: 0,
        data: { error: "Could not reach the web panel API." },
      };
    }
  }

  async function syncSession() {
    const res = await apiFetch("/api/session");
    if (res.ok && res.data && res.data.authenticated) {
      state.role = String(res.data.role || "viewer").toLowerCase();
      state.username = String(res.data.username || "");
    }
    updateNavVisibility();
  }

  function updateNavVisibility() {
    const navBtn = document.getElementById("mm-nav-btn");
    if (!navBtn) return;
    if (roleAllowsAdmin()) {
      navBtn.classList.remove("hidden");
    } else {
      navBtn.classList.add("hidden");
    }
  }

  function formatCoord(n) {
    const num = Number(n);
    if (!Number.isFinite(num)) return "0.0";
    return num.toFixed(1);
  }

  function showFormError(msg) {
    const box = document.getElementById("mm-form-error");
    if (!box) return;
    if (!msg) {
      box.textContent = "";
      box.classList.add("hidden");
      return;
    }
    box.textContent = String(msg);
    box.classList.remove("hidden");
  }

  function setPosStatus(msg, isError) {
    const node = document.getElementById("mm-pos-status");
    if (!node) return;
    node.textContent = msg || "";
    node.className = isError ? "error-text mm-pos-status" : "muted mm-pos-status";
  }

  function setTableBannerError(msg) {
    const box = document.getElementById("mm-table-error");
    if (!box) return;
    if (!msg) {
      box.textContent = "";
      box.classList.add("hidden");
      return;
    }
    box.textContent = String(msg);
    box.classList.remove("hidden");
  }

  // ---- View switching ----

  function hideMapMarkersView() {
    const sec = document.getElementById("view-map-markers");
    const navBtn = document.getElementById("mm-nav-btn");
    if (sec) sec.classList.add("hidden");
    if (navBtn) {
      navBtn.classList.remove("active");
      navBtn.removeAttribute("aria-current");
    }
  }

  function openMapMarkersView() {
    document.querySelectorAll("main.main > section.view").forEach(function (sec) {
      sec.classList.add("hidden");
    });
    document.querySelectorAll(".nav-btn").forEach(function (btn) {
      btn.classList.remove("active");
      btn.removeAttribute("aria-current");
    });
    const sec = document.getElementById("view-map-markers");
    const navBtn = document.getElementById("mm-nav-btn");
    if (sec) sec.classList.remove("hidden");
    if (navBtn) {
      navBtn.classList.add("active");
      navBtn.setAttribute("aria-current", "page");
    }
    // Close mobile sidebar drawer if open
    const sidebar = document.getElementById("panel-nav");
    const mobileBtn = document.getElementById("mobile-nav-toggle");
    if (sidebar && sidebar.classList.contains("open")) {
      sidebar.classList.remove("open");
      if (mobileBtn) mobileBtn.setAttribute("aria-expanded", "false");
    }
    loadMarkersAndPlayers();
  }

  // ---- Data loading ----

  async function loadMarkersAndPlayers() {
    state.loading = true;
    await syncSession();
    if (!roleAllowsAdmin()) {
      setTableBannerError("Admin role is required to view or manage map markers.");
      renderSummary();
      renderTable();
      state.loading = false;
      return;
    }

    const [markersRes, playersRes] = await Promise.all([
      apiFetch("/api/ops/map-markers"),
      apiFetch("/api/players"),
    ]);

    if (playersRes.ok && Array.isArray(playersRes.data)) {
      state.players = playersRes.data;
    } else {
      state.players = [];
    }
    renderOnlinePlayerPicker();

    if (!markersRes.ok) {
      setTableBannerError(
        extractErrorText(markersRes.data, "Could not load map markers from server.")
      );
      state.markers = [];
    } else {
      setTableBannerError("");
      const list = Array.isArray(markersRes.data)
        ? markersRes.data
        : markersRes.data && Array.isArray(markersRes.data.markers)
          ? markersRes.data.markers
          : [];
      state.markers = list;
    }
    state.loading = false;
    renderSummary();
    renderTable();
  }

  function renderOnlinePlayerPicker() {
    const sel = document.getElementById("mm-online-player-select");
    if (!sel) return;
    const opts = [];
    const defaultOpt = el("option", "", "Auto-match my admin account");
    defaultOpt.value = "";
    opts.push(defaultOpt);

    state.players.forEach(function (p) {
      if (!p || !Array.isArray(p.pos) || p.pos.length < 3) return;
      const opt = el(
        "option",
        "",
        "#" +
          String(p.id) +
          " " +
          String(p.nickname || "Player") +
          " (" +
          formatCoord(p.pos[0]) +
          ", " +
          formatCoord(p.pos[1]) +
          ", " +
          formatCoord(p.pos[2]) +
          ")"
      );
      opt.value = String(p.id);
      opts.push(opt);
    });
    sel.replaceChildren.apply(sel, opts);
    if (state.players.length > 0) {
      sel.classList.remove("hidden");
    } else {
      sel.classList.add("hidden");
    }
  }

  async function handleUseMyPosition() {
    setPosStatus("Checking online players…", false);
    const res = await apiFetch("/api/players");
    if (!res.ok || !Array.isArray(res.data)) {
      setPosStatus(
        extractErrorText(res.data, "Could not read online players from the server."),
        true
      );
      return;
    }
    state.players = res.data;
    renderOnlinePlayerPicker();

    const sel = document.getElementById("mm-online-player-select");
    const chosenId = sel && sel.value ? String(sel.value) : "";
    let match = null;

    if (chosenId) {
      match = state.players.find(function (p) {
        return p && String(p.id) === chosenId && Array.isArray(p.pos) && p.pos.length >= 3;
      });
    }
    if (!match && state.username) {
      const targetUser = state.username.trim().toLowerCase();
      match = state.players.find(function (p) {
        if (!p || !Array.isArray(p.pos) || p.pos.length < 3) return false;
        const nick = String(p.nickname || "").trim().toLowerCase();
        const ident = String(p.identity_id || "").trim().toLowerCase();
        return nick === targetUser || ident === targetUser;
      });
    }
    if (!match && state.players.length === 1) {
      const only = state.players[0];
      if (only && Array.isArray(only.pos) && only.pos.length >= 3) {
        match = only;
      }
    }

    if (!match) {
      if (state.players.length === 0) {
        setPosStatus("No admin is currently online in-game.", true);
      } else {
        setPosStatus(
          "Your panel username did not match an online player. Pick your character from the selector and try again.",
          true
        );
      }
      return;
    }

    const xInput = document.getElementById("mm-x");
    const yInput = document.getElementById("mm-y");
    const zInput = document.getElementById("mm-z");
    if (xInput) xInput.value = Number(match.pos[0]).toFixed(2);
    if (yInput) yInput.value = Number(match.pos[1]).toFixed(2);
    if (zInput) zInput.value = Number(match.pos[2]).toFixed(2);
    setPosStatus(
      "Filled from " +
        String(match.nickname || "player #" + match.id) +
        " (" +
        formatCoord(match.pos[0]) +
        ", " +
        formatCoord(match.pos[1]) +
        ", " +
        formatCoord(match.pos[2]) +
        ").",
      false
    );
  }

  // ---- Rendering ----

  function renderSummary() {
    const total = state.markers.length;
    let runtimeCount = 0;
    let configCount = 0;
    state.markers.forEach(function (m) {
      if (m && m.source === "config") {
        configCount += 1;
      } else {
        runtimeCount += 1;
      }
    });

    const totalEl = document.getElementById("mm-kpi-total");
    const rtEl = document.getElementById("mm-kpi-runtime");
    const cfgEl = document.getElementById("mm-kpi-config");
    const pillEl = document.getElementById("mm-nav-count");
    if (totalEl) totalEl.textContent = String(total);
    if (rtEl) rtEl.textContent = String(runtimeCount);
    if (cfgEl) cfgEl.textContent = String(configCount);
    if (pillEl) pillEl.textContent = String(total);
  }

  function renderTable() {
    const tbody = document.getElementById("mm-markers-tbody");
    if (!tbody) return;

    const q = state.search.trim().toLowerCase();
    const filtered = state.markers.filter(function (m) {
      if (!m) return false;
      const isConfig = m.source === "config";
      if (state.sourceFilter === "config" && !isConfig) return false;
      if (state.sourceFilter === "runtime" && isConfig) return false;
      if (!q) return true;
      const hay = [
        m.id || "",
        m.label || "",
        m.job || "",
        isConfig ? "from config" : "runtime",
      ]
        .join(" ")
        .toLowerCase();
      return hay.indexOf(q) !== -1;
    });

    if (filtered.length === 0) {
      const tr = el("tr");
      const td = el(
        "td",
        "empty",
        state.markers.length === 0
          ? "No map markers yet. Use the form below to add your first runtime marker."
          : "No markers match the current filter."
      );
      td.colSpan = 6;
      tr.appendChild(td);
      tbody.replaceChildren(tr);
      return;
    }

    const rows = filtered.map(function (m) {
      const isConfig = m.source === "config";
      const tr = el("tr", isConfig ? "mm-row-config" : "mm-row-runtime");

      // Col 1: Label & ID
      const tdLabel = el("td");
      tdLabel.setAttribute("data-label", "Marker");
      const labelWrap = el("div", "mm-cell-stack");
      labelWrap.appendChild(el("span", "mm-marker-label", m.label || "Untitled"));
      labelWrap.appendChild(el("span", "mono muted mm-marker-id", m.id || "—"));
      tdLabel.appendChild(labelWrap);
      tr.appendChild(tdLabel);

      // Col 2: Source
      const tdSource = el("td");
      tdSource.setAttribute("data-label", "Source");
      if (isConfig) {
        tdSource.appendChild(el("span", "badge mm-badge-config", "from config"));
      } else {
        tdSource.appendChild(el("span", "badge mm-badge-runtime", "runtime"));
      }
      tr.appendChild(tdSource);

      // Col 3: Coords
      const tdCoords = el("td", "mono");
      tdCoords.setAttribute("data-label", "Coords");
      const c = m.coords || {};
      tdCoords.textContent =
        formatCoord(c.x) + ", " + formatCoord(c.y) + ", " + formatCoord(c.z);
      tr.appendChild(tdCoords);

      // Col 4: Blip
      const tdBlip = el("td");
      tdBlip.setAttribute("data-label", "Blip");
      const blipWrap = el("div", "mm-cell-stack");
      blipWrap.appendChild(
        el(
          "span",
          "mono",
          "Sprite " +
            String(m.sprite !== undefined ? m.sprite : 1) +
            " · Colour " +
            String(m.colour !== undefined ? m.colour : 0) +
            " · Scale " +
            Number(m.scale !== undefined ? m.scale : 0.9).toFixed(2)
        )
      );
      blipWrap.appendChild(
        el("span", "muted", m.short_range === false ? "Always on minimap" : "Short range")
      );
      tdBlip.appendChild(blipWrap);
      tr.appendChild(tdBlip);

      // Col 5: Options (radius, job, 3D marker)
      const tdOpts = el("td");
      tdOpts.setAttribute("data-label", "Options");
      const optGroup = el("div", "mm-tag-list");
      if (m.radius !== undefined && m.radius !== null) {
        optGroup.appendChild(el("span", "badge badge-info", "Radius " + Number(m.radius) + "m"));
      }
      if (m.job) {
        optGroup.appendChild(el("span", "badge badge-warn", "Job: " + String(m.job)));
      }
      if (m.marker && typeof m.marker === "object") {
        optGroup.appendChild(
          el(
            "span",
            "badge mm-badge-3d",
            "3D #" +
              String(m.marker.type !== undefined ? m.marker.type : 1) +
              " (" +
              Number(m.marker.draw_distance || 25) +
              "m)"
          )
        );
      }
      if (optGroup.children.length === 0) {
        optGroup.appendChild(el("span", "muted", "Standard blip"));
      }
      tdOpts.appendChild(optGroup);
      tr.appendChild(tdOpts);

      // Col 6: Actions
      const tdAct = el("td");
      tdAct.setAttribute("data-label", "Actions");
      if (isConfig) {
        tdAct.appendChild(el("span", "muted mm-readonly-note", "Read-only"));
      } else {
        const actions = el("div", "action-group");
        const editBtn = el("button", "btn btn-sm", "Edit");
        editBtn.type = "button";
        editBtn.addEventListener("click", function () {
          beginEditMarker(m);
        });
        actions.appendChild(editBtn);

        const delBtn = el("button", "btn btn-sm btn-danger", "Delete");
        delBtn.type = "button";
        delBtn.addEventListener("click", function () {
          openDeleteModal(m);
        });
        actions.appendChild(delBtn);
        tdAct.appendChild(actions);
      }
      tr.appendChild(tdAct);
      return tr;
    });

    tbody.replaceChildren.apply(tbody, rows);
  }

  // ---- Form helpers & validation ----

  function toggle3dFieldsVisibility() {
    const chk = document.getElementById("mm-enable-3d");
    const box = document.getElementById("mm-3d-fields");
    if (!chk || !box) return;
    if (chk.checked) {
      box.classList.remove("hidden");
    } else {
      box.classList.add("hidden");
    }
  }

  function resetFormToAdd() {
    state.editingId = null;
    showFormError("");
    setPosStatus("", false);

    const setVal = function (id, val) {
      const node = document.getElementById(id);
      if (node) node.value = val;
    };
    setVal("mm-label", "");
    setVal("mm-id", "");
    setVal("mm-x", "");
    setVal("mm-y", "");
    setVal("mm-z", "");
    setVal("mm-sprite", "1");
    setVal("mm-colour", "0");
    setVal("mm-scale", "0.9");
    setVal("mm-radius", "");
    setVal("mm-job", "");
    setVal("mm-3d-type", "1");
    setVal("mm-3d-dist", "25");
    setVal("mm-3d-sx", "1.5");
    setVal("mm-3d-sy", "1.5");
    setVal("mm-3d-sz", "1.0");
    setVal("mm-3d-r", "104");
    setVal("mm-3d-g", "168");
    setVal("mm-3d-b", "41");
    setVal("mm-3d-a", "180");

    const sr = document.getElementById("mm-short-range");
    if (sr) sr.checked = true;
    const chk3d = document.getElementById("mm-enable-3d");
    if (chk3d) chk3d.checked = false;
    toggle3dFieldsVisibility();

    const idInput = document.getElementById("mm-id");
    if (idInput) idInput.disabled = false;

    const title = document.getElementById("mm-form-title");
    const badge = document.getElementById("mm-form-mode-badge");
    const submitBtn = document.getElementById("mm-submit-btn");
    const cancelBtn = document.getElementById("mm-cancel-edit-btn");
    if (title) title.textContent = "Add map marker";
    if (badge) {
      badge.textContent = "New runtime marker";
      badge.className = "badge mm-badge-runtime";
    }
    if (submitBtn) submitBtn.textContent = "Add marker";
    if (cancelBtn) cancelBtn.classList.add("hidden");
  }

  function beginEditMarker(m) {
    if (!m || m.source === "config") return;
    state.editingId = m.id;
    showFormError("");
    setPosStatus("", false);

    const setVal = function (id, val) {
      const node = document.getElementById(id);
      if (node) node.value = val === undefined || val === null ? "" : String(val);
    };
    const c = m.coords || {};
    setVal("mm-label", m.label || "");
    setVal("mm-id", m.id || "");
    setVal("mm-x", c.x !== undefined ? c.x : "");
    setVal("mm-y", c.y !== undefined ? c.y : "");
    setVal("mm-z", c.z !== undefined ? c.z : "");
    setVal("mm-sprite", m.sprite !== undefined ? m.sprite : 1);
    setVal("mm-colour", m.colour !== undefined ? m.colour : 0);
    setVal("mm-scale", m.scale !== undefined ? m.scale : 0.9);
    setVal("mm-radius", m.radius !== undefined && m.radius !== null ? m.radius : "");
    setVal("mm-job", m.job || "");

    const sr = document.getElementById("mm-short-range");
    if (sr) sr.checked = m.short_range !== false;

    const chk3d = document.getElementById("mm-enable-3d");
    if (m.marker && typeof m.marker === "object") {
      if (chk3d) chk3d.checked = true;
      const sz = m.marker.size || {};
      const col = m.marker.colour || m.marker.color || {};
      setVal("mm-3d-type", m.marker.type !== undefined ? m.marker.type : 1);
      setVal("mm-3d-dist", m.marker.draw_distance !== undefined ? m.marker.draw_distance : 25);
      setVal("mm-3d-sx", sz.x !== undefined ? sz.x : 1.5);
      setVal("mm-3d-sy", sz.y !== undefined ? sz.y : 1.5);
      setVal("mm-3d-sz", sz.z !== undefined ? sz.z : 1.0);
      setVal("mm-3d-r", col.r !== undefined ? col.r : 255);
      setVal("mm-3d-g", col.g !== undefined ? col.g : 200);
      setVal("mm-3d-b", col.b !== undefined ? col.b : 0);
      setVal("mm-3d-a", col.a !== undefined ? col.a : 180);
    } else {
      if (chk3d) chk3d.checked = false;
    }
    toggle3dFieldsVisibility();

    const idInput = document.getElementById("mm-id");
    if (idInput) idInput.disabled = true;

    const title = document.getElementById("mm-form-title");
    const badge = document.getElementById("mm-form-mode-badge");
    const submitBtn = document.getElementById("mm-submit-btn");
    const cancelBtn = document.getElementById("mm-cancel-edit-btn");
    if (title) title.textContent = "Edit marker: " + String(m.label || m.id);
    if (badge) {
      badge.textContent = "Editing " + String(m.id);
      badge.className = "badge badge-warn";
    }
    if (submitBtn) submitBtn.textContent = "Save changes";
    if (cancelBtn) cancelBtn.classList.remove("hidden");

    const editorCard = document.getElementById("mm-editor-card");
    if (editorCard && editorCard.scrollIntoView) {
      editorCard.scrollIntoView({ behavior: "smooth", block: "nearest" });
    }
  }

  function parseOptionalNumber(id) {
    const node = document.getElementById(id);
    const raw = node ? String(node.value || "").trim() : "";
    if (!raw) return null;
    const n = Number(raw);
    return Number.isFinite(n) ? n : NaN;
  }

  function buildPayloadFromForm() {
    const label = String((document.getElementById("mm-label") || {}).value || "").trim();
    if (!label) return { error: "label must not be empty" };
    if (label.length > 64) return { error: "label exceeds maximum length of 64" };

    const rawId = String((document.getElementById("mm-id") || {}).value || "").trim();
    if (rawId && !/^[A-Za-z0-9_.\-:]+$/.test(rawId)) {
      return {
        error: "id contains invalid characters (allowed: letters, digits, _, -, ., :)",
      };
    }

    const x = parseOptionalNumber("mm-x");
    const y = parseOptionalNumber("mm-y");
    const z = parseOptionalNumber("mm-z");
    if (x === null || y === null || z === null || Number.isNaN(x) || Number.isNaN(y) || Number.isNaN(z)) {
      return { error: "coords x, y, z must be finite numbers" };
    }
    if (Math.abs(x) > 20000 || Math.abs(y) > 20000 || Math.abs(z) > 20000) {
      return { error: "coords must be within +/-20000.0" };
    }

    const sprite = parseOptionalNumber("mm-sprite");
    const spriteVal = sprite === null ? 1 : sprite;
    if (!Number.isInteger(spriteVal) || spriteVal < 0 || spriteVal > 1000) {
      return { error: "sprite must be between 0 and 1000" };
    }

    const colour = parseOptionalNumber("mm-colour");
    const colourVal = colour === null ? 0 : colour;
    if (!Number.isInteger(colourVal) || colourVal < 0 || colourVal > 85) {
      return { error: "colour must be between 0 and 85" };
    }

    const scale = parseOptionalNumber("mm-scale");
    const scaleVal = scale === null ? 0.9 : scale;
    if (Number.isNaN(scaleVal) || scaleVal < 0.05 || scaleVal > 10.0) {
      return { error: "scale must be between 0.05 and 10.0" };
    }

    const shortRange = Boolean((document.getElementById("mm-short-range") || {}).checked);

    const radius = parseOptionalNumber("mm-radius");
    if (radius !== null && (Number.isNaN(radius) || radius <= 0 || radius > 10000)) {
      return { error: "radius must be a finite number in (0, 10000.0]" };
    }

    const jobRaw = String((document.getElementById("mm-job") || {}).value || "").trim();
    if (jobRaw && (!/^[A-Za-z0-9_\-]+$/.test(jobRaw) || jobRaw.length > 64)) {
      return { error: "job contains invalid characters" };
    }

    let marker3d = null;
    const enable3d = Boolean((document.getElementById("mm-enable-3d") || {}).checked);
    if (enable3d) {
      const mType = parseOptionalNumber("mm-3d-type");
      const mDist = parseOptionalNumber("mm-3d-dist");
      const sx = parseOptionalNumber("mm-3d-sx");
      const sy = parseOptionalNumber("mm-3d-sy");
      const sz = parseOptionalNumber("mm-3d-sz");
      const r = parseOptionalNumber("mm-3d-r");
      const g = parseOptionalNumber("mm-3d-g");
      const b = parseOptionalNumber("mm-3d-b");
      const a = parseOptionalNumber("mm-3d-a");

      if (!Number.isInteger(mType) || mType < 0 || mType > 43) {
        return { error: "marker.type must be an integer in 0..43" };
      }
      if (mDist === null || Number.isNaN(mDist) || mDist < 1 || mDist > 500) {
        return { error: "marker.draw_distance must be a finite number in [1.0, 500.0]" };
      }
      if (
        sx === null || sy === null || sz === null ||
        Number.isNaN(sx) || Number.isNaN(sy) || Number.isNaN(sz) ||
        sx <= 0 || sy <= 0 || sz <= 0 || sx > 50 || sy > 50 || sz > 50
      ) {
        return { error: "marker.size x, y, z must be in (0, 50]" };
      }
      const channels = [
        ["r", r],
        ["g", g],
        ["b", b],
        ["a", a],
      ];
      for (let i = 0; i < channels.length; i++) {
        const ch = channels[i];
        if (!Number.isInteger(ch[1]) || ch[1] < 0 || ch[1] > 255) {
          return { error: "marker.colour." + ch[0] + " must be an integer in 0..255" };
        }
      }
      marker3d = {
        type: mType,
        size: { x: sx, y: sy, z: sz },
        colour: { r: r, g: g, b: b, a: a },
        draw_distance: mDist,
      };
    }

    const def = {
      label: label,
      coords: { x: x, y: y, z: z },
      sprite: spriteVal,
      colour: colourVal,
      scale: scaleVal,
      short_range: shortRange,
      radius: radius,
      job: jobRaw ? jobRaw.toLowerCase() : null,
      marker: marker3d,
    };
    if (!state.editingId && rawId) {
      def.id = rawId;
    }
    return { value: def };
  }

  async function handleFormSubmit(ev) {
    ev.preventDefault();
    showFormError("");
    const built = buildPayloadFromForm();
    if (built.error) {
      showFormError(built.error);
      return;
    }

    const submitBtn = document.getElementById("mm-submit-btn");
    if (submitBtn) submitBtn.disabled = true;

    let res;
    if (state.editingId) {
      res = await apiFetch("/api/ops/map-markers/update", {
        method: "POST",
        body: {
          id: state.editingId,
          partial: built.value,
        },
      });
    } else {
      res = await apiFetch("/api/ops/map-markers/add", {
        method: "POST",
        body: built.value,
      });
    }

    if (submitBtn) submitBtn.disabled = false;

    if (!res.ok) {
      const msg = extractErrorText(res.data, "The server refused this marker change.");
      showFormError(msg);
      showToast(msg, true);
      return;
    }

    const savedId =
      (res.data && res.data.id) || state.editingId || built.value.id || "runtime marker";
    const wasEditing = Boolean(state.editingId);
    resetFormToAdd();
    showToast(
      wasEditing ? "Updated marker " + savedId + "." : "Added marker " + savedId + ".",
      false
    );
    await loadMarkersAndPlayers();
  }

  // ---- Delete confirmation modal ----

  function openDeleteModal(marker) {
    state.pendingDeleteMarker = marker;
    const modal = document.getElementById("mm-delete-modal");
    const desc = document.getElementById("mm-delete-desc");
    if (!modal || !desc) return;
    desc.textContent =
      'Remove runtime marker "' +
      String(marker.label || marker.id) +
      '" (' +
      String(marker.id) +
      ")? Players will immediately lose this blip on the pause map and minimap.";
    modal.classList.remove("hidden");
    const confirmBtn = document.getElementById("mm-delete-confirm");
    if (confirmBtn) confirmBtn.focus();
  }

  function closeDeleteModal() {
    state.pendingDeleteMarker = null;
    const modal = document.getElementById("mm-delete-modal");
    if (modal) modal.classList.add("hidden");
  }

  async function confirmDeleteMarker() {
    const marker = state.pendingDeleteMarker;
    if (!marker) return;
    const confirmBtn = document.getElementById("mm-delete-confirm");
    if (confirmBtn) confirmBtn.disabled = true;

    const res = await apiFetch("/api/ops/map-markers/remove", {
      method: "POST",
      body: { id: marker.id },
    });

    if (confirmBtn) confirmBtn.disabled = false;
    closeDeleteModal();

    if (!res.ok) {
      const msg = extractErrorText(res.data, "Could not remove map marker.");
      setTableBannerError(msg);
      showToast(msg, true);
      return;
    }

    if (state.editingId === marker.id) {
      resetFormToAdd();
    }
    showToast("Removed marker " + String(marker.id) + ".", false);
    await loadMarkersAndPlayers();
  }

  // ---- DOM builder (strict CSP: createElement / textContent only) ----

  function makeField(labelText, inputEl, hintText) {
    const wrap = el("div", "ls-field");
    const lbl = el("label", "field-label", labelText);
    if (inputEl.id) lbl.setAttribute("for", inputEl.id);
    wrap.appendChild(lbl);
    wrap.appendChild(inputEl);
    if (hintText) {
      wrap.appendChild(el("span", "field-hint", hintText));
    }
    return wrap;
  }

  function makeInput(id, type, placeholder, attrs) {
    const inp = el("input", "input");
    inp.id = id;
    inp.type = type;
    if (placeholder) inp.placeholder = placeholder;
    if (attrs) {
      Object.keys(attrs).forEach(function (k) {
        if (k === "className") {
          inp.className = attrs[k];
        } else if (k === "value") {
          inp.value = attrs[k];
        } else if (k === "required") {
          inp.required = Boolean(attrs[k]);
        } else {
          inp.setAttribute(k, String(attrs[k]));
        }
      });
    }
    return inp;
  }

  function buildSection() {
    const section = el("section", "view mm-view hidden");
    section.id = "view-map-markers";

    // KPI Summary
    const kpiGrid = el("div", "mm-kpi-grid");
    const makeKpi = function (label, valId, subText, extraClass) {
      const card = el("div", "mm-kpi-card" + (extraClass ? " " + extraClass : ""));
      card.appendChild(el("div", "kpi-label", label));
      const v = el("div", "kpi-value", "0");
      v.id = valId;
      card.appendChild(v);
      card.appendChild(el("div", "kpi-sub", subText));
      return card;
    };
    kpiGrid.appendChild(makeKpi("Total map markers", "mm-kpi-total", "Synced to connected players"));
    kpiGrid.appendChild(
      makeKpi("Runtime markers", "mm-kpi-runtime", "Editable in this panel & saved to DB", "mm-kpi-accent")
    );
    kpiGrid.appendChild(
      makeKpi("From config", "mm-kpi-config", "Read-only entries from shared/config.lua")
    );
    section.appendChild(kpiGrid);

    // Table Card
    const tableCard = el("div", "card");
    const tableHead = el("div", "card-head toolbar");
    const headText = el("div");
    headText.appendChild(el("h3", "", "Map markers"));
    headText.appendChild(
      el(
        "p",
        "muted",
        "Add, edit, and remove custom blips and 3D ground markers. Entries from shared/config.lua are read-only."
      )
    );
    tableHead.appendChild(headText);

    const toolbarControls = el("div", "action-group mm-toolbar-controls");
    const searchInput = makeInput("mm-search", "search", "Filter label, ID, or job", {
      className: "input search-input",
      "aria-label": "Filter map markers",
    });
    searchInput.addEventListener("input", function () {
      state.search = searchInput.value;
      renderTable();
    });
    toolbarControls.appendChild(searchInput);

    const sourceSel = el("select", "input btn-sm");
    sourceSel.id = "mm-source-filter";
    sourceSel.setAttribute("aria-label", "Filter by marker source");
    [
      ["all", "All sources"],
      ["runtime", "Runtime only"],
      ["config", "From config"],
    ].forEach(function (pair) {
      const opt = el("option", "", pair[1]);
      opt.value = pair[0];
      sourceSel.appendChild(opt);
    });
    sourceSel.addEventListener("change", function () {
      state.sourceFilter = sourceSel.value;
      renderTable();
    });
    toolbarControls.appendChild(sourceSel);

    const refreshBtn = el("button", "btn", "Refresh");
    refreshBtn.id = "mm-refresh-btn";
    refreshBtn.type = "button";
    refreshBtn.addEventListener("click", function () {
      loadMarkersAndPlayers();
    });
    toolbarControls.appendChild(refreshBtn);

    const newBtn = el("button", "btn btn-mm-accent", "+ New marker");
    newBtn.id = "mm-new-btn";
    newBtn.type = "button";
    newBtn.addEventListener("click", function () {
      resetFormToAdd();
      const editor = document.getElementById("mm-editor-card");
      if (editor && editor.scrollIntoView) {
        editor.scrollIntoView({ behavior: "smooth", block: "nearest" });
      }
      const lbl = document.getElementById("mm-label");
      if (lbl) lbl.focus();
    });
    toolbarControls.appendChild(newBtn);

    tableHead.appendChild(toolbarControls);
    tableCard.appendChild(tableHead);

    const tableErr = el("div", "mm-alert mm-table-alert hidden");
    tableErr.id = "mm-table-error";
    tableErr.setAttribute("role", "alert");
    tableCard.appendChild(tableErr);

    const tableWrap = el("div", "table-wrap");
    const table = el("table");
    const thead = el("thead");
    const headRow = el("tr");
    ["Marker", "Source", "Coords (X, Y, Z)", "Blip", "Options", "Actions"].forEach(function (col) {
      headRow.appendChild(el("th", "", col));
    });
    thead.appendChild(headRow);
    table.appendChild(thead);
    const tbody = el("tbody");
    tbody.id = "mm-markers-tbody";
    const initRow = el("tr");
    const initTd = el("td", "empty", "Loading map markers…");
    initTd.colSpan = 6;
    initRow.appendChild(initTd);
    tbody.appendChild(initRow);
    table.appendChild(tbody);
    tableWrap.appendChild(table);
    tableCard.appendChild(tableWrap);
    section.appendChild(tableCard);

    // Add / Edit Form Card
    const editorCard = el("div", "card panel-card mm-editor-card");
    editorCard.id = "mm-editor-card";

    const edHead = el("div", "card-head toolbar");
    const edTitleWrap = el("div");
    const edTitle = el("h3", "", "Add map marker");
    edTitle.id = "mm-form-title";
    edTitleWrap.appendChild(edTitle);
    edTitleWrap.appendChild(
      el(
        "p",
        "muted",
        "Validated with the exact same limits as americasm-map-markers and persisted immediately."
      )
    );
    edHead.appendChild(edTitleWrap);

    const edHeadRight = el("div", "action-group");
    const modeBadge = el("span", "badge mm-badge-runtime", "New runtime marker");
    modeBadge.id = "mm-form-mode-badge";
    edHeadRight.appendChild(modeBadge);

    const cancelEditBtn = el("button", "btn btn-sm hidden", "Cancel edit");
    cancelEditBtn.id = "mm-cancel-edit-btn";
    cancelEditBtn.type = "button";
    cancelEditBtn.addEventListener("click", resetFormToAdd);
    edHeadRight.appendChild(cancelEditBtn);
    edHead.appendChild(edHeadRight);
    editorCard.appendChild(edHead);

    const form = el("form", "ls-form");
    form.id = "mm-form";
    form.setAttribute("autocomplete", "off");
    form.setAttribute("novalidate", "novalidate");
    form.addEventListener("submit", handleFormSubmit);

    const formErr = el("div", "mm-alert hidden");
    formErr.id = "mm-form-error";
    formErr.setAttribute("role", "alert");
    form.appendChild(formErr);

    // Row 1: Label & optional ID
    const identityGrid = el("div", "ls-grid");
    identityGrid.appendChild(
      makeField(
        "Label",
        makeInput("mm-label", "text", "e.g. Harbor Supply Drop", {
          maxlength: "64",
          required: true,
        }),
        "1–64 characters shown on the pause map and minimap."
      )
    );
    identityGrid.appendChild(
      makeField(
        "Marker ID (optional)",
        makeInput("mm-id", "text", "Auto-generated if left blank", {
          className: "input mono",
          maxlength: "64",
        }),
        "Letters, digits, _, -, ., : only."
      )
    );
    form.appendChild(identityGrid);

    // Coordinates inset box with "Use my in-game position"
    const coordsBox = el("div", "mm-inset-box mm-coords-box");
    const coordsHead = el("div", "toolbar mm-inset-head");
    const coordsTitle = el("div");
    coordsTitle.appendChild(el("div", "control-label", "Coordinates"));
    coordsTitle.appendChild(el("div", "muted", "World X, Y, Z within ±20,000."));
    coordsHead.appendChild(coordsTitle);

    const posActions = el("div", "action-group");
    const playerSel = el("select", "input btn-sm hidden");
    playerSel.id = "mm-online-player-select";
    playerSel.setAttribute("aria-label", "Online player for position");
    posActions.appendChild(playerSel);

    const usePosBtn = el("button", "btn btn-sm btn-mm-outline", "Use my in-game position");
    usePosBtn.id = "mm-use-pos-btn";
    usePosBtn.type = "button";
    usePosBtn.addEventListener("click", handleUseMyPosition);
    posActions.appendChild(usePosBtn);
    coordsHead.appendChild(posActions);
    coordsBox.appendChild(coordsHead);

    const posStatus = el("div", "muted mm-pos-status", "");
    posStatus.id = "mm-pos-status";
    posStatus.setAttribute("role", "status");
    coordsBox.appendChild(posStatus);

    const xyzGrid = el("div", "mm-xyz-grid");
    xyzGrid.appendChild(
      makeField(
        "X",
        makeInput("mm-x", "number", "-5284.2", {
          className: "input mono",
          step: "any",
          min: "-20000",
          max: "20000",
          required: true,
        })
      )
    );
    xyzGrid.appendChild(
      makeField(
        "Y",
        makeInput("mm-y", "number", "3466.2", {
          className: "input mono",
          step: "any",
          min: "-20000",
          max: "20000",
          required: true,
        })
      )
    );
    xyzGrid.appendChild(
      makeField(
        "Z",
        makeInput("mm-z", "number", "65.9", {
          className: "input mono",
          step: "any",
          min: "-20000",
          max: "20000",
          required: true,
        })
      )
    );
    coordsBox.appendChild(xyzGrid);
    form.appendChild(coordsBox);

    // Blip appearance & filters grid
    const blipGrid = el("div", "mm-fields-grid");
    blipGrid.appendChild(
      makeField(
        "Sprite (0–1000)",
        makeInput("mm-sprite", "number", "1", {
          className: "input mono",
          min: "0",
          max: "1000",
          step: "1",
          value: "1",
        }),
        "1 Standard · 50 Garage · 52 Shop · 361 Fuel"
      )
    );
    blipGrid.appendChild(
      makeField(
        "Colour (0–85)",
        makeInput("mm-colour", "number", "0", {
          className: "input mono",
          min: "0",
          max: "85",
          step: "1",
          value: "0",
        }),
        "Blip colour palette ID."
      )
    );
    blipGrid.appendChild(
      makeField(
        "Scale (0.05–10.0)",
        makeInput("mm-scale", "number", "0.9", {
          className: "input mono",
          min: "0.05",
          max: "10",
          step: "0.05",
          value: "0.9",
        }),
        "Default 0.90."
      )
    );
    blipGrid.appendChild(
      makeField(
        "Radius in metres (optional)",
        makeInput("mm-radius", "number", "None", {
          className: "input mono",
          min: "0.1",
          max: "10000",
          step: "any",
        }),
        "Adds a translucent area blip up to 10,000 m."
      )
    );
    blipGrid.appendChild(
      makeField(
        "Job filter (optional)",
        makeInput("mm-job", "text", "e.g. police, ems, mechanic", {
          className: "input mono",
          maxlength: "64",
        }),
        "Restricts visibility when ASX jobs are active."
      )
    );

    const srWrap = el("div", "ls-field mm-check-field");
    srWrap.appendChild(el("span", "field-label", "Minimap range"));
    const srLbl = el("label", "inline-check mm-check-box");
    const srChk = el("input");
    srChk.id = "mm-short-range";
    srChk.type = "checkbox";
    srChk.checked = true;
    srLbl.appendChild(srChk);
    srLbl.appendChild(el("span", "", "Short range (show on minimap only when nearby)"));
    srWrap.appendChild(srLbl);
    blipGrid.appendChild(srWrap);
    form.appendChild(blipGrid);

    // Optional 3D Ground Marker section
    const m3dToggleWrap = el("label", "inline-check mm-check-box");
    const m3dChk = el("input");
    m3dChk.id = "mm-enable-3d";
    m3dChk.type = "checkbox";
    m3dChk.addEventListener("change", toggle3dFieldsVisibility);
    m3dToggleWrap.appendChild(m3dChk);
    m3dToggleWrap.appendChild(
      el("span", "", "Include optional 3D ground marker (drawn when players enter draw distance)")
    );
    form.appendChild(m3dToggleWrap);

    const m3dBox = el("div", "mm-inset-box hidden");
    m3dBox.id = "mm-3d-fields";
    m3dBox.appendChild(el("div", "control-label", "3D ground marker settings"));

    const m3dTop = el("div", "ls-grid");
    m3dTop.appendChild(
      makeField(
        "Marker type (0–43)",
        makeInput("mm-3d-type", "number", "1", {
          className: "input mono",
          min: "0",
          max: "43",
          step: "1",
          value: "1",
        })
      )
    );
    m3dTop.appendChild(
      makeField(
        "Draw distance in metres (1–500)",
        makeInput("mm-3d-dist", "number", "25", {
          className: "input mono",
          min: "1",
          max: "500",
          step: "any",
          value: "25",
        })
      )
    );
    m3dBox.appendChild(m3dTop);

    const m3dSizeGrid = el("div", "mm-xyz-grid");
    m3dSizeGrid.appendChild(
      makeField(
        "Size X (0–50)",
        makeInput("mm-3d-sx", "number", "1.5", {
          className: "input mono",
          min: "0.1",
          max: "50",
          step: "0.1",
          value: "1.5",
        })
      )
    );
    m3dSizeGrid.appendChild(
      makeField(
        "Size Y (0–50)",
        makeInput("mm-3d-sy", "number", "1.5", {
          className: "input mono",
          min: "0.1",
          max: "50",
          step: "0.1",
          value: "1.5",
        })
      )
    );
    m3dSizeGrid.appendChild(
      makeField(
        "Size Z (0–50)",
        makeInput("mm-3d-sz", "number", "1.0", {
          className: "input mono",
          min: "0.1",
          max: "50",
          step: "0.1",
          value: "1.0",
        })
      )
    );
    m3dBox.appendChild(m3dSizeGrid);

    const m3dRgbaGrid = el("div", "mm-rgba-grid");
    [
      ["mm-3d-r", "Red (0–255)", "104"],
      ["mm-3d-g", "Green (0–255)", "168"],
      ["mm-3d-b", "Blue (0–255)", "41"],
      ["mm-3d-a", "Alpha (0–255)", "180"],
    ].forEach(function (item) {
      m3dRgbaGrid.appendChild(
        makeField(
          item[1],
          makeInput(item[0], "number", item[2], {
            className: "input mono",
            min: "0",
            max: "255",
            step: "1",
            value: item[2],
          })
        )
      );
    });
    m3dBox.appendChild(m3dRgbaGrid);
    form.appendChild(m3dBox);

    // Submit row
    const actionsRow = el("div", "ls-actions");
    actionsRow.appendChild(
      el("span", "muted", "Changes sync live to players and are logged to admin audit.")
    );
    const submitGroup = el("div", "action-group");
    const resetBtn = el("button", "btn", "Reset form");
    resetBtn.id = "mm-reset-btn";
    resetBtn.type = "button";
    resetBtn.addEventListener("click", resetFormToAdd);
    submitGroup.appendChild(resetBtn);

    const submitBtn = el("button", "btn btn-mm-accent", "Add marker");
    submitBtn.id = "mm-submit-btn";
    submitBtn.type = "submit";
    submitGroup.appendChild(submitBtn);
    actionsRow.appendChild(submitGroup);
    form.appendChild(actionsRow);

    editorCard.appendChild(form);
    section.appendChild(editorCard);

    return section;
  }

  function buildDeleteModal() {
    const backdrop = el("div", "modal-backdrop hidden");
    backdrop.id = "mm-delete-modal";
    backdrop.setAttribute("role", "dialog");
    backdrop.setAttribute("aria-modal", "true");
    backdrop.setAttribute("aria-labelledby", "mm-delete-title");
    backdrop.setAttribute("aria-describedby", "mm-delete-desc");

    const card = el("div", "modal-card");
    const title = el("h3", "", "Delete map marker");
    title.id = "mm-delete-title";
    card.appendChild(title);

    const desc = el("p", "muted", "");
    desc.id = "mm-delete-desc";
    card.appendChild(desc);

    const actions = el("div", "modal-actions");
    const cancelBtn = el("button", "btn", "Cancel");
    cancelBtn.id = "mm-delete-cancel";
    cancelBtn.type = "button";
    cancelBtn.addEventListener("click", closeDeleteModal);
    actions.appendChild(cancelBtn);

    const confirmBtn = el("button", "btn btn-danger", "Delete marker");
    confirmBtn.id = "mm-delete-confirm";
    confirmBtn.type = "button";
    confirmBtn.addEventListener("click", confirmDeleteMarker);
    actions.appendChild(confirmBtn);

    card.appendChild(actions);
    backdrop.appendChild(card);

    backdrop.addEventListener("click", function (ev) {
      if (ev.target === backdrop) closeDeleteModal();
    });
    document.addEventListener("keydown", function (ev) {
      if (ev.key === "Escape" && !backdrop.classList.contains("hidden")) {
        closeDeleteModal();
      }
    });
    return backdrop;
  }

  function mountMapMarkers() {
    const nav = document.querySelector("#panel-nav nav.nav");
    const main = document.querySelector("main.main");
    if (!nav || !main) return;
    if (document.getElementById("mm-nav-btn")) return;

    nav.addEventListener("click", function (ev) {
      const btn = ev.target && ev.target.closest ? ev.target.closest(".nav-btn") : null;
      if (btn && btn.id !== "mm-nav-btn") {
        hideMapMarkersView();
      }
    });

    const navBtn = el("button", "nav-btn mm-nav-btn");
    navBtn.id = "mm-nav-btn";
    navBtn.type = "button";
    navBtn.setAttribute("data-mm-view", "map-markers");
    navBtn.appendChild(
      createSvgIcon("M12 21s-7-5.6-7-11a7 7 0 1 1 14 0c0 5.4-7 11-7 11ZM12 13a3 3 0 1 0 0-6 3 3 0 0 0 0 6Z")
    );
    navBtn.appendChild(el("span", "nav-label", "Map markers"));
    const countPill = el("span", "nav-pill", "—");
    countPill.id = "mm-nav-count";
    navBtn.appendChild(countPill);
    navBtn.addEventListener("click", openMapMarkersView);
    nav.appendChild(navBtn);

    main.appendChild(buildSection());
    document.body.appendChild(buildDeleteModal());

    const refreshAllBtn = document.getElementById("refresh-all-btn");
    if (refreshAllBtn) {
      refreshAllBtn.addEventListener("click", function () {
        const sec = document.getElementById("view-map-markers");
        if (sec && !sec.classList.contains("hidden")) {
          loadMarkersAndPlayers();
        }
      });
    }

    const shell = document.getElementById("app-shell");
    if (shell && typeof MutationObserver === "function") {
      const obs = new MutationObserver(function () {
        if (!shell.classList.contains("hidden")) {
          syncSession();
        }
      });
      obs.observe(shell, { attributes: true, attributeFilter: ["class"] });
    }

    syncSession().then(function () {
      if (window.location && window.location.hash === "#map-markers") {
        openMapMarkersView();
      }
    });
  }

  if (document.readyState === "loading") {
    document.addEventListener("DOMContentLoaded", mountMapMarkers);
  } else {
    mountMapMarkers();
  }
})();
