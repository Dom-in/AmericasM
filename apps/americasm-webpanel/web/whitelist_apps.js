"use strict";

// AmericasM WebPanel — Built-in Whitelist Applications (F02)
// Strict CSP (default-src 'self'): zero inline scripts/styles, zero innerHTML,
// safe DOM creation (document.createElement / textContent / replaceChildren) only,
// 100% English UI, Flat Industrial tokens (zero CSS gradients, zero neon glows).
(function () {
  const STATUS_FILTERS = [
    { key: "pending", label: "Pending" },
    { key: "accepted", label: "Accepted" },
    { key: "rejected", label: "Rejected" },
    { key: "withdrawn", label: "Withdrawn" },
    { key: "all", label: "All" },
  ];

  const FIELD_TYPES = [
    { value: "short_text", label: "Short text" },
    { value: "long_text", label: "Long text" },
    { value: "select", label: "Dropdown select" },
    { value: "checkbox", label: "Checkbox" },
  ];

  const state = {
    statusFilter: "pending",
    searchQuery: "",
    page: {
      total: 0,
      counts: { pending: 0, accepted: 0, rejected: 0, withdrawn: 0 },
      items: [],
    },
    selectedId: null,
    config: null,
    draftFields: [],
    mountedRoot: null,
    banner: null,
  };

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

  function formatUtc(unixSecs) {
    if (!unixSecs) {
      return "—";
    }
    const d = new Date(Number(unixSecs) * 1000);
    if (Number.isNaN(d.getTime())) {
      return "—";
    }
    return d.toISOString().replace("T", " ").slice(0, 19) + " UTC";
  }

  function badgeClassForStatus(status, expired) {
    if (expired) {
      return "badge badge-warn";
    }
    if (status === "accepted") {
      return "badge badge-ok";
    }
    if (status === "rejected") {
      return "badge badge-danger";
    }
    if (status === "withdrawn") {
      return "badge badge-muted";
    }
    return "badge badge-info";
  }

  function statusLabel(status, expired) {
    if (expired) {
      return "Expired";
    }
    if (status === "accepted") {
      return "Accepted";
    }
    if (status === "rejected") {
      return "Rejected";
    }
    if (status === "withdrawn") {
      return "Withdrawn";
    }
    return "Pending";
  }

  async function apiRequest(url, method, bodyObj) {
    const opts = {
      method: method || "GET",
      credentials: "same-origin",
      headers: {},
    };
    if (bodyObj !== undefined) {
      opts.headers["Content-Type"] = "application/json";
      opts.body = JSON.stringify(bodyObj);
    }
    const resp = await fetch(url, opts);
    let data = {};
    try {
      data = await resp.json();
    } catch (_err) {
      data = {};
    }
    return { status: resp.status, ok: resp.ok, data: data };
  }

  function setBanner(kind, message) {
    state.banner = message ? { kind: kind, message: message } : null;
    renderBanner();
  }

  function renderBanner() {
    const node = document.getElementById("wapp-banner");
    if (!node) {
      return;
    }
    if (!state.banner) {
      node.className = "hidden";
      node.textContent = "";
      return;
    }
    node.className = state.banner.kind === "error" ? "error-text" : "field-hint";
    node.textContent = state.banner.message;
  }

  async function loadQueue() {
    const params = new URLSearchParams();
    if (state.statusFilter !== "all") {
      params.set("status", state.statusFilter);
    }
    if (state.searchQuery.trim()) {
      params.set("q", state.searchQuery.trim());
    }
    params.set("limit", "100");

    const res = await apiRequest(
      "/api/whitelist/applications?" + params.toString(),
      "GET"
    );
    if (!res.ok) {
      if (res.status === 401) {
        return;
      }
      if (res.status === 403) {
        setBanner("error", "Insufficient role to view whitelist applications.");
      } else {
        setBanner("error", res.data.error || "Could not load whitelist applications.");
      }
      return;
    }
    state.page = {
      total: Number(res.data.total) || 0,
      counts: res.data.counts || { pending: 0, accepted: 0, rejected: 0, withdrawn: 0 },
      items: Array.isArray(res.data.items) ? res.data.items : [],
    };
    if (
      state.selectedId &&
      !state.page.items.some(function (a) {
        return a.application_id === state.selectedId;
      })
    ) {
      state.selectedId = state.page.items.length > 0 ? state.page.items[0].application_id : null;
    } else if (!state.selectedId && state.page.items.length > 0) {
      state.selectedId = state.page.items[0].application_id;
    }
    renderQueue();
    renderDetail();
  }

  async function loadConfig() {
    const res = await apiRequest("/api/whitelist/applications/config", "GET");
    if (!res.ok) {
      if (res.status === 403) {
        setBanner("error", "Insufficient role to load whitelist application settings.");
      }
      return;
    }
    state.config = res.data;
    state.draftFields = Array.isArray(res.data.fields)
      ? res.data.fields.map(function (f) {
          return {
            id: String(f.id || ""),
            label: String(f.label || ""),
            field_type: String(f.field_type || "short_text"),
            required: Boolean(f.required),
            max_len: Number(f.max_len) || 256,
            options: Array.isArray(f.options) ? f.options.map(String) : [],
            placeholder: String(f.placeholder || ""),
            help_text: String(f.help_text || ""),
          };
        })
      : [];
    renderConfigForm();
  }

  async function submitDecision(app, decision) {
    const noteEl = document.getElementById("wapp-decision-note");
    const autoWlEl = document.getElementById("wapp-auto-wl");
    const note = noteEl ? noteEl.value.trim() : "";
    const addToWhitelist = autoWlEl ? Boolean(autoWlEl.checked) : true;

    const res = await apiRequest("/api/whitelist/applications/review", "POST", {
      application_id: app.application_id,
      decision: decision,
      decision_note: note,
      expected_revision: Number(app.revision) || 1,
      add_to_whitelist: addToWhitelist,
    });

    if (!res.ok) {
      if (res.status === 409) {
        setBanner(
          "error",
          "Conflict: this application changed (withdrawn, expired, or reviewed in another tab). Queue refreshed."
        );
        await loadQueue();
        return;
      }
      if (res.status === 403) {
        setBanner(
          "error",
          "Permission denied: your account role can no longer review whitelist applications."
        );
        return;
      }
      setBanner("error", res.data.error || "Could not record review decision.");
      return;
    }

    setBanner(
      "info",
      "Application " +
        app.application_id +
        " marked as " +
        (decision === "accept" ? "accepted." : "rejected.")
    );
    await loadQueue();
  }

  async function deleteApplication(appId) {
    const res = await apiRequest("/api/whitelist/applications/delete", "POST", {
      application_id: appId,
    });
    if (!res.ok) {
      setBanner("error", res.data.error || "Could not delete application record.");
      return;
    }
    setBanner("info", "Deleted application " + appId + ".");
    state.selectedId = null;
    await loadQueue();
  }

  async function runRetentionPurge() {
    const res = await apiRequest("/api/whitelist/applications/purge", "POST", {});
    if (!res.ok) {
      setBanner("error", res.data.error || "Could not run retention cleanup.");
      return;
    }
    const expired = Number(res.data.expired_pending) || 0;
    const deleted = Number(res.data.deleted_applications) || 0;
    setBanner(
      "info",
      "Retention cleanup finished: " +
        expired +
        " expired, " +
        deleted +
        " aged records deleted."
    );
    await loadQueue();
  }

  async function saveConfig(ev) {
    ev.preventDefault();
    const enabledEl = document.getElementById("wapp-cfg-enabled");
    const introEl = document.getElementById("wapp-cfg-intro");
    const cdEl = document.getElementById("wapp-cfg-cooldown");
    const wcdEl = document.getElementById("wapp-cfg-wcooldown");
    const expEl = document.getElementById("wapp-cfg-expiry");
    const retEl = document.getElementById("wapp-cfg-retention");
    const autoWlEl = document.getElementById("wapp-cfg-autowl");
    const roleEl = document.getElementById("wapp-cfg-minrole");
    const hookEl = document.getElementById("wapp-cfg-webhook");
    const clearHookEl = document.getElementById("wapp-cfg-clearhook");
    const notifySubEl = document.getElementById("wapp-cfg-notify-sub");
    const notifyDecEl = document.getElementById("wapp-cfg-notify-dec");

    const payload = {
      enabled: Boolean(enabledEl && enabledEl.checked),
      intro_text: introEl ? introEl.value.trim() : "",
      cooldown_secs: Math.max(0, Math.round((Number(cdEl && cdEl.value) || 0) * 3600)),
      withdraw_cooldown_secs: Math.max(0, Math.round((Number(wcdEl && wcdEl.value) || 0) * 60)),
      expiry_secs: Math.max(0, Math.round((Number(expEl && expEl.value) || 0) * 86400)),
      retention_secs: Math.max(0, Math.round((Number(retEl && retEl.value) || 0) * 86400)),
      auto_whitelist_on_accept: Boolean(autoWlEl && autoWlEl.checked),
      min_review_role: roleEl ? roleEl.value : "admin",
      notify_discord_on_submit: Boolean(notifySubEl && notifySubEl.checked),
      notify_discord_on_decision: Boolean(notifyDecEl && notifyDecEl.checked),
      fields: state.draftFields.map(function (f) {
        return {
          id: f.id.trim().toLowerCase(),
          label: f.label.trim(),
          field_type: f.field_type,
          required: Boolean(f.required),
          max_len: Math.max(1, Math.min(1024, Number(f.max_len) || 256)),
          options: f.field_type === "select" ? f.options : [],
          placeholder: f.placeholder.trim(),
          help_text: f.help_text.trim(),
        };
      }),
    };

    if (clearHookEl && clearHookEl.checked) {
      payload.clear_discord_webhook = true;
    } else if (hookEl && hookEl.value.trim()) {
      payload.discord_webhook_url = hookEl.value.trim();
    }

    const res = await apiRequest("/api/whitelist/applications/config", "POST", payload);
    if (!res.ok) {
      setBanner("error", res.data.error || "Could not save whitelist application settings.");
      return;
    }
    if (hookEl) {
      hookEl.value = "";
    }
    if (clearHookEl) {
      clearHookEl.checked = false;
    }
    setBanner("info", "Whitelist application settings saved.");
    await loadConfig();
  }

  function renderQueue() {
    const tabsWrap = document.getElementById("wapp-filter-tabs");
    if (tabsWrap) {
      const frag = document.createDocumentFragment();
      STATUS_FILTERS.forEach(function (item) {
        const count =
          item.key === "all"
            ? state.page.counts.pending +
              state.page.counts.accepted +
              state.page.counts.rejected +
              state.page.counts.withdrawn
            : Number(state.page.counts[item.key]) || 0;
        const btn = el(
          "button",
          state.statusFilter === item.key ? "btn btn-sm btn-primary" : "btn btn-sm",
          item.label + " (" + count + ")"
        );
        btn.type = "button";
        btn.addEventListener("click", function () {
          state.statusFilter = item.key;
          loadQueue();
        });
        frag.appendChild(btn);
      });
      tabsWrap.replaceChildren(frag);
    }

    const tbody = document.getElementById("wapp-tbody");
    if (!tbody) {
      return;
    }
    const frag = document.createDocumentFragment();
    if (state.page.items.length === 0) {
      const tr = document.createElement("tr");
      const td = el("td", "empty", "No whitelist applications match the current filter.");
      td.colSpan = 5;
      tr.appendChild(td);
      frag.appendChild(tr);
      tbody.replaceChildren(frag);
      return;
    }

    state.page.items.forEach(function (app) {
      const tr = document.createElement("tr");
      const tdId = el("td", "mono", app.application_id);
      const tdApplicant = document.createElement("td");
      tdApplicant.appendChild(el("div", "", app.display_name || "Player"));
      tdApplicant.appendChild(el("div", "mono muted", app.identity_id));

      const tdSubmitted = el("td", "mono", formatUtc(app.submitted_at_unix));
      const tdStatus = document.createElement("td");
      tdStatus.appendChild(
        el(
          "span",
          badgeClassForStatus(app.status, app.expired),
          statusLabel(app.status, app.expired)
        )
      );

      const tdAct = document.createElement("td");
      const inspectBtn = el(
        "button",
        state.selectedId === app.application_id ? "btn btn-sm btn-primary" : "btn btn-sm",
        "Inspect"
      );
      inspectBtn.type = "button";
      inspectBtn.addEventListener("click", function () {
        state.selectedId = app.application_id;
        renderQueue();
        renderDetail();
      });
      tdAct.appendChild(inspectBtn);

      tr.appendChild(tdId);
      tr.appendChild(tdApplicant);
      tr.appendChild(tdSubmitted);
      tr.appendChild(tdStatus);
      tr.appendChild(tdAct);
      frag.appendChild(tr);
    });
    tbody.replaceChildren(frag);
  }

  function renderDetail() {
    const panel = document.getElementById("wapp-detail");
    if (!panel) {
      return;
    }
    const app = state.page.items.find(function (a) {
      return a.application_id === state.selectedId;
    });
    const frag = document.createDocumentFragment();
    if (!app) {
      frag.appendChild(el("p", "muted", "Select an application from the table to review its answers."));
      panel.replaceChildren(frag);
      return;
    }

    const head = el("div", "card-head toolbar");
    const titleWrap = document.createElement("div");
    titleWrap.appendChild(el("h4", "", app.display_name + " · " + app.application_id));
    titleWrap.appendChild(el("p", "mono muted", app.identity_id + " · Rev " + app.revision));
    head.appendChild(titleWrap);
    head.appendChild(
      el(
        "span",
        badgeClassForStatus(app.status, app.expired),
        statusLabel(app.status, app.expired)
      )
    );
    frag.appendChild(head);

    const meta = el("div", "info-list");
    const rows = [
      ["Submitted", formatUtc(app.submitted_at_unix)],
      ["Expires", app.expires_at_unix ? formatUtc(app.expires_at_unix) : "Never"],
      ["Decided", app.decided_at_unix ? formatUtc(app.decided_at_unix) : "Pending review"],
      ["Reviewed by", app.decided_by || "—"],
    ];
    rows.forEach(function (pair) {
      const row = el("div", "info-row");
      row.appendChild(el("span", "muted", pair[0]));
      row.appendChild(el("span", "mono", pair[1]));
      meta.appendChild(row);
    });
    frag.appendChild(meta);

    const answersTitle = el("h4", "field-label", "Submitted answers");
    frag.appendChild(answersTitle);

    const answersWrap = el("div", "info-list");
    const answers = Array.isArray(app.answers) ? app.answers : [];
    if (answers.length === 0) {
      answersWrap.appendChild(el("p", "muted", "No answers recorded."));
    } else {
      const labelById = {};
      if (state.config && Array.isArray(state.config.fields)) {
        state.config.fields.forEach(function (f) {
          labelById[String(f.id || "")] = String(f.label || f.id || "");
        });
      }
      answers.forEach(function (ans) {
        const box = el("div", "ls-field");
        const heading = labelById[ans.field_id] || ans.field_id;
        box.appendChild(el("div", "field-label", heading));
        box.appendChild(el("p", "", ans.value || "—"));
        answersWrap.appendChild(box);
      });
    }
    frag.appendChild(answersWrap);

    if (app.decision_note) {
      const noteBox = el("div", "ls-field");
      noteBox.appendChild(el("div", "field-label", "Decision note"));
      noteBox.appendChild(el("p", "muted", app.decision_note));
      frag.appendChild(noteBox);
    }

    if (app.status === "pending") {
      const reviewWrap = el("div", "ls-form");
      const noteField = el("div", "ls-field");
      const noteLabel = el("label", "field-label", "Decision note (shown to applicant)");
      noteLabel.htmlFor = "wapp-decision-note";
      const noteInput = el("input", "input");
      noteInput.id = "wapp-decision-note";
      noteInput.type = "text";
      noteInput.maxLength = 256;
      noteInput.placeholder = "Optional welcome note or feedback";
      noteField.appendChild(noteLabel);
      noteField.appendChild(noteInput);
      reviewWrap.appendChild(noteField);

      const autoLabel = el("label", "inline-check");
      const autoCheck = document.createElement("input");
      autoCheck.id = "wapp-auto-wl";
      autoCheck.type = "checkbox";
      autoCheck.checked = state.config ? Boolean(state.config.auto_whitelist_on_accept) : true;
      autoLabel.appendChild(autoCheck);
      autoLabel.appendChild(el("span", "", "Automatically add player ID to whitelist on accept"));
      reviewWrap.appendChild(autoLabel);

      const actions = el("div", "action-group");
      const acceptBtn = el("button", "btn btn-primary", "Accept application");
      acceptBtn.type = "button";
      acceptBtn.addEventListener("click", function () {
        submitDecision(app, "accept");
      });
      const rejectBtn = el("button", "btn btn-danger", "Reject application");
      rejectBtn.type = "button";
      rejectBtn.addEventListener("click", function () {
        submitDecision(app, "reject");
      });
      actions.appendChild(acceptBtn);
      actions.appendChild(rejectBtn);
      reviewWrap.appendChild(actions);
      frag.appendChild(reviewWrap);
    }

    const footerActions = el("div", "action-group");
    const delBtn = el("button", "btn btn-sm btn-ghost", "Delete record");
    delBtn.type = "button";
    delBtn.addEventListener("click", function () {
      deleteApplication(app.application_id);
    });
    footerActions.appendChild(delBtn);
    frag.appendChild(footerActions);

    panel.replaceChildren(frag);
  }

  function renderDraftFields() {
    const wrap = document.getElementById("wapp-fields-editor");
    if (!wrap) {
      return;
    }
    const frag = document.createDocumentFragment();
    state.draftFields.forEach(function (field, idx) {
      const card = el("div", "switch-card");
      const grid = el("div", "ls-grid");

      const idBox = el("div", "ls-field");
      idBox.appendChild(el("label", "field-label", "Field ID (slug)"));
      const idIn = el("input", "input mono");
      idIn.type = "text";
      idIn.maxLength = 32;
      idIn.value = field.id;
      idIn.addEventListener("input", function () {
        field.id = idIn.value;
      });
      idBox.appendChild(idIn);
      grid.appendChild(idBox);

      const lblBox = el("div", "ls-field");
      lblBox.appendChild(el("label", "field-label", "Question label"));
      const lblIn = el("input", "input");
      lblIn.type = "text";
      lblIn.maxLength = 96;
      lblIn.value = field.label;
      lblIn.addEventListener("input", function () {
        field.label = lblIn.value;
      });
      lblBox.appendChild(lblIn);
      grid.appendChild(lblBox);

      const typeBox = el("div", "ls-field");
      typeBox.appendChild(el("label", "field-label", "Input type"));
      const typeSel = el("select", "input");
      FIELD_TYPES.forEach(function (opt) {
        const o = el("option", "", opt.label);
        o.value = opt.value;
        o.selected = field.field_type === opt.value;
        typeSel.appendChild(o);
      });
      typeSel.addEventListener("change", function () {
        field.field_type = typeSel.value;
        if (field.field_type === "select" && field.options.length === 0) {
          field.options = ["Option 1", "Option 2"];
        }
        renderDraftFields();
      });
      typeBox.appendChild(typeSel);
      grid.appendChild(typeBox);

      const lenBox = el("div", "ls-field");
      lenBox.appendChild(el("label", "field-label", "Max characters"));
      const lenIn = el("input", "input mono");
      lenIn.type = "number";
      lenIn.min = "1";
      lenIn.max = "1024";
      lenIn.value = String(field.max_len || 256);
      lenIn.addEventListener("input", function () {
        field.max_len = Number(lenIn.value) || 256;
      });
      lenBox.appendChild(lenIn);
      grid.appendChild(lenBox);

      if (field.field_type === "select") {
        const optBox = el("div", "ls-field");
        optBox.appendChild(el("label", "field-label", "Options (comma-separated)"));
        const optIn = el("input", "input");
        optIn.type = "text";
        optIn.value = field.options.join(", ");
        optIn.addEventListener("input", function () {
          field.options = optIn.value
            .split(",")
            .map(function (s) {
              return s.trim();
            })
            .filter(Boolean);
        });
        optBox.appendChild(optIn);
        grid.appendChild(optBox);
      }

      const reqLabel = el("label", "inline-check");
      const reqIn = document.createElement("input");
      reqIn.type = "checkbox";
      reqIn.checked = Boolean(field.required);
      reqIn.addEventListener("change", function () {
        field.required = reqIn.checked;
      });
      reqLabel.appendChild(reqIn);
      reqLabel.appendChild(el("span", "", "Required"));
      grid.appendChild(reqLabel);

      const removeBtn = el("button", "btn btn-sm btn-danger", "Remove");
      removeBtn.type = "button";
      removeBtn.disabled = state.draftFields.length <= 1;
      removeBtn.addEventListener("click", function () {
        state.draftFields.splice(idx, 1);
        renderDraftFields();
      });

      card.appendChild(grid);
      card.appendChild(removeBtn);
      frag.appendChild(card);
    });
    wrap.replaceChildren(frag);
  }

  function renderConfigForm() {
    const cfg = state.config;
    if (!cfg) {
      return;
    }
    const setChecked = function (id, val) {
      const n = document.getElementById(id);
      if (n) {
        n.checked = Boolean(val);
      }
    };
    const setValue = function (id, val) {
      const n = document.getElementById(id);
      if (n) {
        n.value = String(val);
      }
    };
    setChecked("wapp-cfg-enabled", cfg.enabled);
    setValue("wapp-cfg-intro", cfg.intro_text || "");
    setValue("wapp-cfg-cooldown", Math.round((Number(cfg.cooldown_secs) || 0) / 3600));
    setValue("wapp-cfg-wcooldown", Math.round((Number(cfg.withdraw_cooldown_secs) || 0) / 60));
    setValue("wapp-cfg-expiry", Math.round((Number(cfg.expiry_secs) || 0) / 86400));
    setValue("wapp-cfg-retention", Math.round((Number(cfg.retention_secs) || 0) / 86400));
    setChecked("wapp-cfg-autowl", cfg.auto_whitelist_on_accept);
    setValue("wapp-cfg-minrole", cfg.min_review_role || "admin");
    setChecked("wapp-cfg-notify-sub", cfg.notify_discord_on_submit);
    setChecked("wapp-cfg-notify-dec", cfg.notify_discord_on_decision);

    const statusBadge = document.getElementById("wapp-webhook-status");
    if (statusBadge) {
      statusBadge.className = cfg.discord_webhook_configured
        ? "badge badge-ok"
        : "badge badge-muted";
      statusBadge.textContent = cfg.discord_webhook_configured
        ? "Configured (" + (cfg.discord_webhook_redacted || "redacted") + ")"
        : "Not configured";
    }
    renderDraftFields();
  }

  function buildUiTree(container) {
    const frag = document.createDocumentFragment();

    // Card 1: Review Queue
    const queueCard = el("div", "card panel-card");
    const qHead = el("div", "card-head toolbar");
    const qTitle = document.createElement("div");
    qTitle.appendChild(el("h3", "", "Whitelist applications"));
    qTitle.appendChild(
      el(
        "p",
        "muted",
        "Review server-browser applications bound to each player's Ed25519 identity."
      )
    );
    qHead.appendChild(qTitle);

    const qActions = el("div", "action-group");
    const searchInput = el("input", "input search-input");
    searchInput.id = "wapp-search";
    searchInput.type = "search";
    searchInput.placeholder = "Search ID, name, or cta:…";
    searchInput.addEventListener("input", function () {
      state.searchQuery = searchInput.value;
      loadQueue();
    });
    const refreshBtn = el("button", "btn btn-sm", "Refresh");
    refreshBtn.type = "button";
    refreshBtn.addEventListener("click", function () {
      refresh();
    });
    const purgeBtn = el("button", "btn btn-sm", "Run retention purge");
    purgeBtn.type = "button";
    purgeBtn.addEventListener("click", runRetentionPurge);
    qActions.appendChild(searchInput);
    qActions.appendChild(refreshBtn);
    qActions.appendChild(purgeBtn);
    qHead.appendChild(qActions);
    queueCard.appendChild(qHead);

    const banner = el("p", "hidden");
    banner.id = "wapp-banner";
    banner.setAttribute("role", "status");
    queueCard.appendChild(banner);

    const tabs = el("div", "action-group");
    tabs.id = "wapp-filter-tabs";
    queueCard.appendChild(tabs);

    const split = el("div", "split-grid");

    const tableWrap = el("div", "table-wrap");
    const table = document.createElement("table");
    const thead = document.createElement("thead");
    const headRow = document.createElement("tr");
    ["Application", "Applicant", "Submitted", "Status", "Action"].forEach(function (h) {
      headRow.appendChild(el("th", "", h));
    });
    thead.appendChild(headRow);
    table.appendChild(thead);
    const tbody = document.createElement("tbody");
    tbody.id = "wapp-tbody";
    table.appendChild(tbody);
    tableWrap.appendChild(table);

    const detailWrap = el("div", "card panel-card");
    detailWrap.id = "wapp-detail";

    split.appendChild(tableWrap);
    split.appendChild(detailWrap);
    queueCard.appendChild(split);
    frag.appendChild(queueCard);

    // Card 2: Form Builder & Retention Configuration
    const cfgCard = el("div", "card panel-card");
    const cfgHead = el("div", "card-head toolbar");
    const cfgTitle = document.createElement("div");
    cfgTitle.appendChild(el("h3", "", "Application form & settings"));
    cfgTitle.appendChild(
      el(
        "p",
        "muted",
        "Opt in to built-in applications, customize questions, set cooldowns, and optionally notify Discord."
      )
    );
    cfgHead.appendChild(cfgTitle);
    const hookBadge = el("span", "badge badge-muted", "Not configured");
    hookBadge.id = "wapp-webhook-status";
    cfgHead.appendChild(hookBadge);
    cfgCard.appendChild(cfgHead);

    const form = el("form", "ls-form");
    form.id = "wapp-config-form";
    form.autocomplete = "off";
    form.addEventListener("submit", saveConfig);

    const enabledLbl = el("label", "inline-check");
    const enabledIn = document.createElement("input");
    enabledIn.id = "wapp-cfg-enabled";
    enabledIn.type = "checkbox";
    enabledLbl.appendChild(enabledIn);
    enabledLbl.appendChild(el("span", "", "Accept whitelist applications from the server browser"));
    form.appendChild(enabledLbl);

    const introField = el("div", "ls-field");
    const introLbl = el("label", "field-label", "Applicant instructions");
    introLbl.htmlFor = "wapp-cfg-intro";
    const introIn = el("textarea", "input ls-textarea");
    introIn.id = "wapp-cfg-intro";
    introIn.rows = 2;
    introIn.maxLength = 512;
    introField.appendChild(introLbl);
    introField.appendChild(introIn);
    form.appendChild(introField);

    const grid = el("div", "ls-grid");
    const numInputs = [
      ["wapp-cfg-cooldown", "Rejection cooldown (hours)", 0, 720, 24],
      ["wapp-cfg-wcooldown", "Withdrawal cooldown (minutes)", 0, 43200, 60],
      ["wapp-cfg-expiry", "Application expiry (days, 0 = never)", 0, 180, 14],
      ["wapp-cfg-retention", "Retention window (days, 0 = forever)", 0, 365, 90],
    ];
    numInputs.forEach(function (spec) {
      const box = el("div", "ls-field");
      const l = el("label", "field-label", spec[1]);
      l.htmlFor = spec[0];
      const inp = el("input", "input mono");
      inp.id = spec[0];
      inp.type = "number";
      inp.min = String(spec[2]);
      inp.max = String(spec[3]);
      inp.value = String(spec[4]);
      box.appendChild(l);
      box.appendChild(inp);
      grid.appendChild(box);
    });

    const roleBox = el("div", "ls-field");
    const roleLbl = el("label", "field-label", "Minimum staff role to review");
    roleLbl.htmlFor = "wapp-cfg-minrole";
    const roleSel = el("select", "input");
    roleSel.id = "wapp-cfg-minrole";
    [
      ["moderator", "Moderator"],
      ["admin", "Admin"],
      ["superadmin", "Superadmin"],
    ].forEach(function (pair) {
      const o = el("option", "", pair[1]);
      o.value = pair[0];
      roleSel.appendChild(o);
    });
    roleBox.appendChild(roleLbl);
    roleBox.appendChild(roleSel);
    grid.appendChild(roleBox);

    const hookBox = el("div", "ls-field");
    const hookLbl = el("label", "field-label", "Discord webhook URL (HTTPS only, stored redacted)");
    hookLbl.htmlFor = "wapp-cfg-webhook";
    const hookIn = el("input", "input mono");
    hookIn.id = "wapp-cfg-webhook";
    hookIn.type = "password";
    hookIn.placeholder = "https://discord.com/api/webhooks/…";
    hookBox.appendChild(hookLbl);
    hookBox.appendChild(hookIn);
    grid.appendChild(hookBox);
    form.appendChild(grid);

    const checks = [
      ["wapp-cfg-autowl", "Automatically add accepted players to the server whitelist"],
      ["wapp-cfg-notify-sub", "Send Discord notification on new submissions"],
      ["wapp-cfg-notify-dec", "Send Discord notification on accept/reject decisions"],
      ["wapp-cfg-clearhook", "Clear stored Discord webhook URL on save"],
    ];
    checks.forEach(function (pair) {
      const lbl = el("label", "inline-check");
      const inp = document.createElement("input");
      inp.id = pair[0];
      inp.type = "checkbox";
      lbl.appendChild(inp);
      lbl.appendChild(el("span", "", pair[1]));
      form.appendChild(lbl);
    });

    const fieldsHead = el("div", "card-head toolbar");
    fieldsHead.appendChild(el("h4", "", "Application form questions"));
    const addFieldBtn = el("button", "btn btn-sm", "Add question");
    addFieldBtn.type = "button";
    addFieldBtn.addEventListener("click", function () {
      if (state.draftFields.length >= 16) {
        setBanner("error", "Maximum of 16 questions reached.");
        return;
      }
      state.draftFields.push({
        id: "question_" + (state.draftFields.length + 1),
        label: "New question",
        field_type: "short_text",
        required: true,
        max_len: 256,
        options: [],
        placeholder: "",
        help_text: "",
      });
      renderDraftFields();
    });
    fieldsHead.appendChild(addFieldBtn);
    form.appendChild(fieldsHead);

    const fieldsEditor = el("div", "ls-form");
    fieldsEditor.id = "wapp-fields-editor";
    form.appendChild(fieldsEditor);

    const saveRow = el("div", "action-group");
    const saveBtn = el("button", "btn btn-primary", "Save application settings");
    saveBtn.type = "submit";
    saveRow.appendChild(saveBtn);
    form.appendChild(saveRow);

    cfgCard.appendChild(form);
    frag.appendChild(cfgCard);

    container.replaceChildren(frag);
  }

  async function refresh() {
    await Promise.all([loadQueue(), loadConfig()]);
  }

  function mount(rootEl) {
    if (!rootEl) {
      return;
    }
    let mountNode = document.getElementById("wapp-module-root");
    if (!mountNode) {
      mountNode = el("div", "");
      mountNode.id = "wapp-module-root";
      rootEl.appendChild(mountNode);
    }
    state.mountedRoot = mountNode;
    buildUiTree(mountNode);
    refresh();
  }

  window.AmericasMWhitelistApps = {
    mount: mount,
    refresh: refresh,
  };

  document.addEventListener("DOMContentLoaded", function () {
    const whitelistView = document.getElementById("view-whitelist");
    if (whitelistView) {
      mount(whitelistView);
    }
    const navBtn = document.querySelector('[data-view="whitelist"]');
    if (navBtn) {
      navBtn.addEventListener("click", function () {
        refresh();
      });
    }
    const wlRefresh = document.getElementById("refresh-whitelist-btn");
    if (wlRefresh) {
      wlRefresh.addEventListener("click", function () {
        refresh();
      });
    }
  });
})();
