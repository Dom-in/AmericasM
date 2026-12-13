"use strict";

// AmericasM Admin WebPanel — Interactive Versioned Server Rules Editor (F08).
// Strict CSP (default-src 'self'): safe DOM APIs only (textContent, createElement,
// replaceChildren), 100% English copy, Flat Industrial Design #2.
(function () {
  const RULES_VIEW_ID = "server-rules";
  const CATEGORIES = ["general", "roleplay", "combat", "economy", "staff"];

  const rulesState = {
    mounted: false,
    loaded: false,
    role: "viewer",
    config: {
      enabled: false,
      require_acceptance: false,
      require_scroll_to_bottom: true,
      accept_timeout_secs: 0,
      decline_kick_message: "You declined the server rules.",
    },
    current: null,
    history: [],
    acceptances: [],
    draftTitle: "Server Rules",
    draftSummary: "",
    draftEditorialOnly: false,
    draftForceReaccept: false,
    draftRules: [],
    draftDirty: false,
    selectedFromVer: 0,
    selectedToVer: 0,
    lastDiff: null,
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

  function isAdminRole(role) {
    const r = String(role || "").toLowerCase();
    return r === "admin" || r === "superadmin" || r === "owner";
  }

  function formatUtc(unixSecs) {
    const n = Number(unixSecs) || 0;
    if (n <= 0) {
      return "—";
    }
    try {
      return new Date(n * 1000).toISOString().replace("T", " ").slice(0, 19) + " UTC";
    } catch (_err) {
      return String(n);
    }
  }

  function slugifyRuleId(raw, fallbackIndex) {
    const cleaned = String(raw || "")
      .trim()
      .toLowerCase()
      .replace(/[^a-z0-9]+/g, "-")
      .replace(/^-+|-+$/g, "")
      .slice(0, 48);
    return cleaned || "rule-" + String(fallbackIndex + 1);
  }

  function showNotice(text, isError) {
    const box = document.getElementById("sr-status-banner");
    if (!box) {
      return;
    }
    box.textContent = text;
    box.className = isError ? "error-text" : "muted";
  }

  async function apiRequest(method, url, bodyObj) {
    const opts = {
      method: method,
      credentials: "same-origin",
      headers: {},
    };
    if (bodyObj !== undefined) {
      opts.headers["Content-Type"] = "application/json";
      opts.body = JSON.stringify(bodyObj);
    }
    const resp = await window.fetch(url, opts);
    let data = {};
    try {
      data = await resp.json();
    } catch (_err) {
      data = {};
    }
    if (!resp.ok) {
      const msg = (data && data.error) || "Request failed (HTTP " + String(resp.status) + ")";
      throw new Error(msg);
    }
    return data;
  }

  function activateRulesView() {
    document.querySelectorAll(".nav-btn").forEach(function (btn) {
      const active = btn.dataset.view === RULES_VIEW_ID;
      btn.classList.toggle("active", active);
      if (active) {
        btn.setAttribute("aria-current", "page");
      } else {
        btn.removeAttribute("aria-current");
      }
    });
    document.querySelectorAll("main.main > section.view").forEach(function (sec) {
      sec.classList.toggle("hidden", sec.id !== "view-" + RULES_VIEW_ID);
    });
    if (!rulesState.loaded) {
      refreshAll();
    }
  }

  function buildNavButton() {
    const btn = el("button", "nav-btn");
    btn.type = "button";
    btn.id = "nav-server-rules-btn";
    btn.dataset.view = RULES_VIEW_ID;

    const svgNS = "http://www.w3.org/2000/svg";
    const svg = document.createElementNS(svgNS, "svg");
    svg.setAttribute("viewBox", "0 0 24 24");
    svg.setAttribute("aria-hidden", "true");
    const path = document.createElementNS(svgNS, "path");
    path.setAttribute("d", "M6 3h12v18H6z M9 8h6 M9 12h6 M9 16h4");
    svg.appendChild(path);

    const label = el("span", "nav-label", "Server rules");
    const pill = el("span", "nav-pill", "Off");
    pill.id = "nav-rules-pill";

    btn.appendChild(svg);
    btn.appendChild(label);
    btn.appendChild(pill);

    btn.addEventListener("click", function () {
      activateRulesView();
    });
    return btn;
  }

  function buildSection() {
    const sec = el("section", "view hidden");
    sec.id = "view-" + RULES_VIEW_ID;

    // 1. Policy Card
    const policyCard = el("div", "card panel-card");
    const policyHead = el("div", "card-head toolbar");
    const policyTitles = el("div");
    policyTitles.appendChild(el("h3", "", "Interactive server rules"));
    policyTitles.appendChild(
      el(
        "p",
        "muted",
        "Require players to explicitly accept versioned server rules before spawning. Acceptances are bound to each player's Ed25519 identity."
      )
    );
    const policyActions = el("div", "action-group");
    const activeBadge = el("span", "badge badge-muted", "No version published");
    activeBadge.id = "sr-version-badge";
    const refreshBtn = el("button", "btn", "Refresh");
    refreshBtn.type = "button";
    refreshBtn.id = "sr-refresh-btn";
    refreshBtn.addEventListener("click", function () {
      refreshAll();
    });
    policyActions.appendChild(activeBadge);
    policyActions.appendChild(refreshBtn);
    policyHead.appendChild(policyTitles);
    policyHead.appendChild(policyActions);
    policyCard.appendChild(policyHead);

    const statusBanner = el("p", "muted", "Configure interactive rules policy and publish versioned updates below.");
    statusBanner.id = "sr-status-banner";
    statusBanner.setAttribute("role", "status");
    policyCard.appendChild(statusBanner);

    const policyForm = el("form", "ls-form");
    policyForm.id = "sr-policy-form";
    policyForm.autocomplete = "off";

    const policyGrid = el("div", "ls-grid");

    function checkboxField(id, labelText) {
      const wrap = el("div", "ls-field");
      const lbl = el("label", "inline-check");
      const cb = document.createElement("input");
      cb.type = "checkbox";
      cb.id = id;
      lbl.appendChild(cb);
      lbl.appendChild(el("span", "", labelText));
      wrap.appendChild(lbl);
      return wrap;
    }

    policyGrid.appendChild(checkboxField("sr-enabled", "Enable interactive rules"));
    policyGrid.appendChild(checkboxField("sr-require-accept", "Require acceptance before spawning"));
    policyGrid.appendChild(checkboxField("sr-require-scroll", "Require scrolling to bottom before accepting"));

    const timeoutField = el("div", "ls-field");
    const timeoutLbl = el("label", "field-label", "Acceptance timeout (seconds, 0 = disabled)");
    timeoutLbl.htmlFor = "sr-timeout-secs";
    const timeoutInp = el("input", "input mono");
    timeoutInp.type = "number";
    timeoutInp.min = "0";
    timeoutInp.max = "3600";
    timeoutInp.id = "sr-timeout-secs";
    timeoutInp.value = "0";
    timeoutField.appendChild(timeoutLbl);
    timeoutField.appendChild(timeoutInp);
    policyGrid.appendChild(timeoutField);

    const declineField = el("div", "ls-field");
    const declineLbl = el("label", "field-label", "Decline disconnect reason");
    declineLbl.htmlFor = "sr-decline-msg";
    const declineInp = el("input", "input");
    declineInp.type = "text";
    declineInp.maxLength = 160;
    declineInp.id = "sr-decline-msg";
    declineInp.placeholder = "You declined the server rules.";
    declineField.appendChild(declineLbl);
    declineField.appendChild(declineInp);
    policyGrid.appendChild(declineField);

    policyForm.appendChild(policyGrid);

    const policyFoot = el("div", "ls-actions");
    const policyMetrics = el("span", "muted mono", "Pending pre-spawn: 0 · Current acceptances: 0");
    policyMetrics.id = "sr-metrics-line";
    const savePolicyBtn = el("button", "btn btn-primary", "Save policy");
    savePolicyBtn.type = "submit";
    savePolicyBtn.id = "sr-save-policy-btn";
    policyFoot.appendChild(policyMetrics);
    policyFoot.appendChild(savePolicyBtn);
    policyForm.appendChild(policyFoot);
    policyForm.addEventListener("submit", onSavePolicy);

    policyCard.appendChild(policyForm);
    sec.appendChild(policyCard);

    // 2. Rules Draft & Publish Editor Card
    const editorCard = el("div", "card panel-card");
    const editorHead = el("div", "card-head toolbar");
    const editorTitles = el("div");
    editorTitles.appendChild(el("h3", "", "Rules editor and publisher"));
    editorTitles.appendChild(
      el(
        "p",
        "muted",
        "Edit structured rules and publish a new version. Material changes automatically require players to review a structured diff and re-accept."
      )
    );
    const editorBtns = el("div", "action-group");
    const addRuleBtn = el("button", "btn", "Add rule");
    addRuleBtn.type = "button";
    addRuleBtn.id = "sr-add-rule-btn";
    addRuleBtn.addEventListener("click", function () {
      const idx = rulesState.draftRules.length;
      rulesState.draftRules.push({
        id: "rule-" + String(idx + 1),
        title: "",
        body: "",
        category: "general",
        required: true,
      });
      rulesState.draftDirty = true;
      renderDraftRules();
    });
    editorBtns.appendChild(addRuleBtn);
    editorHead.appendChild(editorTitles);
    editorHead.appendChild(editorBtns);
    editorCard.appendChild(editorHead);

    const draftForm = el("form", "ls-form");
    draftForm.id = "sr-publish-form";
    draftForm.autocomplete = "off";

    const metaGrid = el("div", "ls-grid");
    const titleField = el("div", "ls-field");
    const titleLbl = el("label", "field-label", "Rules document title");
    titleLbl.htmlFor = "sr-doc-title";
    const titleInp = el("input", "input");
    titleInp.type = "text";
    titleInp.id = "sr-doc-title";
    titleInp.maxLength = 96;
    titleInp.placeholder = "Server Rules";
    titleField.appendChild(titleLbl);
    titleField.appendChild(titleInp);

    const summaryField = el("div", "ls-field");
    const summaryLbl = el("label", "field-label", "Version change summary");
    summaryLbl.htmlFor = "sr-doc-summary";
    const summaryInp = el("input", "input");
    summaryInp.type = "text";
    summaryInp.id = "sr-doc-summary";
    summaryInp.maxLength = 256;
    summaryInp.placeholder = "Describe what changed in this version";
    summaryField.appendChild(summaryLbl);
    summaryField.appendChild(summaryInp);

    const modeField = el("div", "ls-field");
    const modeLbl = el("label", "field-label", "Acceptance renewal mode");
    modeLbl.htmlFor = "sr-change-mode";
    const modeSel = el("select", "input");
    modeSel.id = "sr-change-mode";
    const optAuto = el("option", "", "Material change (require renewed acceptance)");
    optAuto.value = "material";
    const optEdit = el("option", "", "Editorial metadata only (skip re-accept if rules unchanged)");
    optEdit.value = "editorial";
    modeSel.appendChild(optAuto);
    modeSel.appendChild(optEdit);
    modeField.appendChild(modeLbl);
    modeField.appendChild(modeSel);

    metaGrid.appendChild(titleField);
    metaGrid.appendChild(summaryField);
    metaGrid.appendChild(modeField);
    draftForm.appendChild(metaGrid);

    const rulesListHost = el("div");
    rulesListHost.id = "sr-draft-rules-list";
    draftForm.appendChild(rulesListHost);

    const publishActions = el("div", "ls-actions");
    const publishHint = el(
      "span",
      "muted",
      "Publishing creates an immutable version and refreshes any player currently reading an older prompt."
    );
    const publishBtn = el("button", "btn btn-primary", "Publish new version");
    publishBtn.type = "submit";
    publishBtn.id = "sr-publish-btn";
    publishActions.appendChild(publishHint);
    publishActions.appendChild(publishBtn);
    draftForm.appendChild(publishActions);
    draftForm.addEventListener("submit", onPublishVersion);

    editorCard.appendChild(draftForm);
    sec.appendChild(editorCard);

    // 3. Version History & Structured Diff Viewer
    const historyCard = el("div", "card panel-card");
    const historyHead = el("div", "card-head toolbar");
    const historyTitles = el("div");
    historyTitles.appendChild(el("h3", "", "Version history and diff"));
    historyTitles.appendChild(el("p", "muted", "Compare any two published versions to inspect added, modified, or removed rules."));
    const diffControls = el("div", "action-group");
    const fromSel = el("select", "input btn-sm");
    fromSel.id = "sr-diff-from";
    fromSel.setAttribute("aria-label", "Compare from version");
    const toSel = el("select", "input btn-sm");
    toSel.id = "sr-diff-to";
    toSel.setAttribute("aria-label", "Compare to version");
    const diffBtn = el("button", "btn", "Compare");
    diffBtn.type = "button";
    diffBtn.id = "sr-diff-btn";
    diffBtn.addEventListener("click", onCompareDiff);
    diffControls.appendChild(fromSel);
    diffControls.appendChild(toSel);
    diffControls.appendChild(diffBtn);
    historyHead.appendChild(historyTitles);
    historyHead.appendChild(diffControls);
    historyCard.appendChild(historyHead);

    const diffHost = el("div");
    diffHost.id = "sr-diff-output";
    historyCard.appendChild(diffHost);

    const histTableWrap = el("div", "table-wrap");
    const histTable = el("table");
    const histThead = el("thead");
    const histHeadRow = el("tr");
    ["Version", "Material", "Rules", "Published by", "Published (UTC)", "Summary"].forEach(function (h) {
      histHeadRow.appendChild(el("th", "", h));
    });
    histThead.appendChild(histHeadRow);
    const histTbody = el("tbody");
    histTbody.id = "sr-history-tbody";
    histTable.appendChild(histThead);
    histTable.appendChild(histTbody);
    histTableWrap.appendChild(histTable);
    historyCard.appendChild(histTableWrap);
    sec.appendChild(historyCard);

    // 4. Recorded Player Acceptances Table
    const accCard = el("div", "card panel-card");
    const accHead = el("div", "card-head toolbar");
    const accTitles = el("div");
    accTitles.appendChild(el("h3", "", "Player acceptances"));
    accTitles.appendChild(el("p", "muted", "Ed25519 identities that have accepted server rules. Revoke an entry to require re-acceptance on next join."));
    accHead.appendChild(accTitles);
    accCard.appendChild(accHead);

    const accTableWrap = el("div", "table-wrap");
    const accTable = el("table");
    const accThead = el("thead");
    const accHeadRow = el("tr");
    ["Ed25519 Identity", "Accepted version", "Status", "Accepted (UTC)", "Action"].forEach(function (h) {
      accHeadRow.appendChild(el("th", "", h));
    });
    accThead.appendChild(accHeadRow);
    const accTbody = el("tbody");
    accTbody.id = "sr-acceptances-tbody";
    accTable.appendChild(accThead);
    accTable.appendChild(accTbody);
    accTableWrap.appendChild(accTable);
    accCard.appendChild(accTableWrap);
    sec.appendChild(accCard);

    return sec;
  }

  function renderDraftRules() {
    const host = document.getElementById("sr-draft-rules-list");
    if (!host) {
      return;
    }
    const editable = isAdminRole(rulesState.role);
    const frag = document.createDocumentFragment();

    if (rulesState.draftRules.length === 0) {
      frag.appendChild(el("p", "muted", "No rules in draft yet. Click 'Add rule' to create one."));
      host.replaceChildren(frag);
      return;
    }

    rulesState.draftRules.forEach(function (rule, idx) {
      const card = el("div", "preset-card");
      const head = el("div", "preset-head");
      head.appendChild(el("h4", "", "Rule #" + String(idx + 1)));

      const rowBtns = el("div", "action-group");
      if (editable) {
        const upBtn = el("button", "btn btn-sm", "Up");
        upBtn.type = "button";
        upBtn.disabled = idx === 0;
        upBtn.addEventListener("click", function () {
          if (idx > 0) {
            const tmp = rulesState.draftRules[idx - 1];
            rulesState.draftRules[idx - 1] = rulesState.draftRules[idx];
            rulesState.draftRules[idx] = tmp;
            rulesState.draftDirty = true;
            renderDraftRules();
          }
        });
        const downBtn = el("button", "btn btn-sm", "Down");
        downBtn.type = "button";
        downBtn.disabled = idx === rulesState.draftRules.length - 1;
        downBtn.addEventListener("click", function () {
          if (idx + 1 < rulesState.draftRules.length) {
            const tmp = rulesState.draftRules[idx + 1];
            rulesState.draftRules[idx + 1] = rulesState.draftRules[idx];
            rulesState.draftRules[idx] = tmp;
            rulesState.draftDirty = true;
            renderDraftRules();
          }
        });
        const delBtn = el("button", "btn btn-sm btn-danger", "Remove");
        delBtn.type = "button";
        delBtn.addEventListener("click", function () {
          rulesState.draftRules.splice(idx, 1);
          rulesState.draftDirty = true;
          renderDraftRules();
        });
        rowBtns.appendChild(upBtn);
        rowBtns.appendChild(downBtn);
        rowBtns.appendChild(delBtn);
      }
      head.appendChild(rowBtns);
      card.appendChild(head);

      const grid = el("div", "ls-grid");

      const idField = el("div", "ls-field");
      idField.appendChild(el("label", "field-label", "Rule ID slug"));
      const idInp = el("input", "input mono");
      idInp.type = "text";
      idInp.maxLength = 48;
      idInp.value = rule.id || "";
      idInp.disabled = !editable;
      idInp.placeholder = "respect";
      idInp.addEventListener("input", function () {
        rule.id = idInp.value;
        rulesState.draftDirty = true;
      });
      idField.appendChild(idInp);

      const catField = el("div", "ls-field");
      catField.appendChild(el("label", "field-label", "Category"));
      const catSel = el("select", "input");
      catSel.disabled = !editable;
      CATEGORIES.forEach(function (cat) {
        const opt = el("option", "", cat);
        opt.value = cat;
        if ((rule.category || "general") === cat) {
          opt.selected = true;
        }
        catSel.appendChild(opt);
      });
      catSel.addEventListener("change", function () {
        rule.category = catSel.value;
        rulesState.draftDirty = true;
      });
      catField.appendChild(catSel);

      const titleField = el("div", "ls-field");
      titleField.appendChild(el("label", "field-label", "Rule title"));
      const titleInp = el("input", "input");
      titleInp.type = "text";
      titleInp.maxLength = 96;
      titleInp.value = rule.title || "";
      titleInp.disabled = !editable;
      titleInp.placeholder = "Respect all players and staff";
      titleInp.addEventListener("input", function () {
        rule.title = titleInp.value;
        rulesState.draftDirty = true;
      });
      titleField.appendChild(titleInp);

      const reqField = el("div", "ls-field");
      const reqLbl = el("label", "inline-check");
      const reqCb = document.createElement("input");
      reqCb.type = "checkbox";
      reqCb.checked = rule.required !== false;
      reqCb.disabled = !editable;
      reqCb.addEventListener("change", function () {
        rule.required = reqCb.checked;
        rulesState.draftDirty = true;
      });
      reqLbl.appendChild(reqCb);
      reqLbl.appendChild(el("span", "", "Mandatory rule"));
      reqField.appendChild(reqLbl);

      const bodyField = el("div", "ls-field");
      bodyField.appendChild(el("label", "field-label", "Rule details"));
      const bodyTa = el("textarea", "input ls-textarea");
      bodyTa.rows = 3;
      bodyTa.maxLength = 512;
      bodyTa.value = rule.body || "";
      bodyTa.disabled = !editable;
      bodyTa.placeholder = "Clear explanation of what is expected and prohibited.";
      bodyTa.addEventListener("input", function () {
        rule.body = bodyTa.value;
        rulesState.draftDirty = true;
      });
      bodyField.appendChild(bodyTa);

      grid.appendChild(idField);
      grid.appendChild(catField);
      grid.appendChild(titleField);
      grid.appendChild(reqField);
      grid.appendChild(bodyField);

      card.appendChild(grid);
      frag.appendChild(card);
    });

    host.replaceChildren(frag);
  }

  function renderPolicyAndBadges(statusData) {
    const cfg = (statusData && statusData.config) || rulesState.config;
    const cur = (statusData && statusData.current) || null;
    rulesState.config = cfg;
    rulesState.current = cur;

    const editable = isAdminRole(rulesState.role);
    const enabledEl = document.getElementById("sr-enabled");
    const reqEl = document.getElementById("sr-require-accept");
    const scrollEl = document.getElementById("sr-require-scroll");
    const timeoutEl = document.getElementById("sr-timeout-secs");
    const declineEl = document.getElementById("sr-decline-msg");
    const saveBtn = document.getElementById("sr-save-policy-btn");
    const publishBtn = document.getElementById("sr-publish-btn");
    const addBtn = document.getElementById("sr-add-rule-btn");

    if (enabledEl) {
      enabledEl.checked = Boolean(cfg.enabled);
      enabledEl.disabled = !editable;
    }
    if (reqEl) {
      reqEl.checked = Boolean(cfg.require_acceptance);
      reqEl.disabled = !editable;
    }
    if (scrollEl) {
      scrollEl.checked = cfg.require_scroll_to_bottom !== false;
      scrollEl.disabled = !editable;
    }
    if (timeoutEl) {
      timeoutEl.value = String(Number(cfg.accept_timeout_secs) || 0);
      timeoutEl.disabled = !editable;
    }
    if (declineEl) {
      declineEl.value = String(cfg.decline_kick_message || "You declined the server rules.");
      declineEl.disabled = !editable;
    }
    if (saveBtn) {
      saveBtn.disabled = !editable;
    }
    if (publishBtn) {
      publishBtn.disabled = !editable;
    }
    if (addBtn) {
      addBtn.disabled = !editable;
    }

    const badge = document.getElementById("sr-version-badge");
    const pill = document.getElementById("nav-rules-pill");
    if (cur && cur.version) {
      const label = "v" + String(cur.version) + " (mat v" + String(cur.material_version || cur.version) + ")";
      if (badge) {
        badge.textContent = label;
        badge.className = cfg.enabled && cfg.require_acceptance ? "badge badge-ok" : "badge badge-info";
      }
      if (pill) {
        pill.textContent = cfg.enabled ? "v" + String(cur.version) : "Off";
      }
      const docTitle = document.getElementById("sr-doc-title");
      if (docTitle && !docTitle.value) {
        docTitle.value = cur.title || "Server Rules";
      }
      if (Array.isArray(cur.rules) && !rulesState.draftDirty) {
        rulesState.draftRules = cur.rules.map(function (r) {
          return {
            id: r.id,
            title: r.title,
            body: r.body,
            category: r.category || "general",
            required: r.required !== false,
          };
        });
      }
    } else {
      if (badge) {
        badge.textContent = "No version published";
        badge.className = "badge badge-muted";
      }
      if (pill) {
        pill.textContent = cfg.enabled ? "On" : "Off";
      }
    }

    const metrics = document.getElementById("sr-metrics-line");
    if (metrics && statusData) {
      metrics.textContent =
        "Pending pre-spawn: " +
        String(Number(statusData.pending_sessions) || 0) +
        " · Current acceptances: " +
        String(Number(statusData.current_acceptances) || 0) +
        " / " +
        String(Number(statusData.total_acceptances) || 0);
    }
    renderDraftRules();
  }

  function renderHistory(versions) {
    rulesState.history = Array.isArray(versions) ? versions : [];
    const tbody = document.getElementById("sr-history-tbody");
    const fromSel = document.getElementById("sr-diff-from");
    const toSel = document.getElementById("sr-diff-to");
    if (!tbody || !fromSel || !toSel) {
      return;
    }

    const frag = document.createDocumentFragment();
    if (rulesState.history.length === 0) {
      const tr = el("tr");
      const td = el("td", "muted", "No rule versions published yet.");
      td.colSpan = 6;
      tr.appendChild(td);
      frag.appendChild(tr);
    } else {
      rulesState.history.forEach(function (v) {
        const tr = el("tr");
        tr.appendChild(el("td", "mono", "v" + String(v.version)));
        const matTd = el("td");
        matTd.appendChild(
          el(
            "span",
            v.is_material ? "badge badge-warn" : "badge badge-muted",
            v.is_material ? "Material" : "Editorial"
          )
        );
        tr.appendChild(matTd);
        tr.appendChild(el("td", "mono", String(Array.isArray(v.rules) ? v.rules.length : 0)));
        tr.appendChild(el("td", "", v.published_by || "—"));
        tr.appendChild(el("td", "mono", formatUtc(v.published_at_unix)));
        tr.appendChild(el("td", "", v.summary || "—"));
        frag.appendChild(tr);
      });
    }
    tbody.replaceChildren(frag);

    const fromFrag = document.createDocumentFragment();
    const toFrag = document.createDocumentFragment();
    const zeroOpt = el("option", "", "Initial (v0)");
    zeroOpt.value = "0";
    fromFrag.appendChild(zeroOpt);

    rulesState.history.forEach(function (v, idx) {
      const o1 = el("option", "", "v" + String(v.version));
      o1.value = String(v.version);
      if (idx === 1) {
        o1.selected = true;
      }
      fromFrag.appendChild(o1);

      const o2 = el("option", "", "v" + String(v.version));
      o2.value = String(v.version);
      if (idx === 0) {
        o2.selected = true;
      }
      toFrag.appendChild(o2);
    });
    fromSel.replaceChildren(fromFrag);
    toSel.replaceChildren(toFrag);
  }

  function renderDiff(diff) {
    const host = document.getElementById("sr-diff-output");
    if (!host) {
      return;
    }
    if (!diff) {
      host.replaceChildren();
      return;
    }
    const wrap = el("div", "preset-card");
    const head = el("div", "preset-head");
    head.appendChild(
      el(
        "h4",
        "",
        "Diff v" + String(diff.from_version) + " -> v" + String(diff.to_version)
      )
    );
    head.appendChild(
      el(
        "span",
        diff.has_material_changes ? "badge badge-warn" : "badge badge-ok",
        diff.has_material_changes ? "Material changes" : "No material changes"
      )
    );
    wrap.appendChild(head);

    const list = el("div");
    (diff.added || []).forEach(function (r) {
      const row = el("p", "", "+ ADDED [" + r.id + "] " + r.title + " — " + r.body);
      list.appendChild(row);
    });
    (diff.modified || []).forEach(function (m) {
      const row = el(
        "p",
        "",
        "~ MODIFIED [" +
          m.id +
          "] (" +
          (m.changed_fields || []).join(", ") +
          "): " +
          m.old_title +
          " -> " +
          m.new_title +
          " | " +
          m.old_body +
          " -> " +
          m.new_body
      );
      list.appendChild(row);
    });
    (diff.removed || []).forEach(function (r) {
      const row = el("p", "", "- REMOVED [" + r.id + "] " + r.title);
      list.appendChild(row);
    });
    if (
      (!diff.added || diff.added.length === 0) &&
      (!diff.modified || diff.modified.length === 0) &&
      (!diff.removed || diff.removed.length === 0)
    ) {
      list.appendChild(
        el(
          "p",
          "muted",
          "No rule text changes (" + String(diff.unchanged_count || 0) + " unchanged)."
        )
      );
    }
    wrap.appendChild(list);
    host.replaceChildren(wrap);
  }

  function renderAcceptances(data) {
    const tbody = document.getElementById("sr-acceptances-tbody");
    if (!tbody) {
      return;
    }
    const rows = (data && Array.isArray(data.acceptances) && data.acceptances) || [];
    const editable = isAdminRole(rulesState.role);
    const frag = document.createDocumentFragment();
    if (rows.length === 0) {
      const tr = el("tr");
      const td = el("td", "muted", "No player acceptances recorded yet.");
      td.colSpan = 5;
      tr.appendChild(td);
      frag.appendChild(tr);
    } else {
      rows.forEach(function (rec) {
        const tr = el("tr");
        tr.appendChild(el("td", "mono", rec.identity_id));
        tr.appendChild(el("td", "mono", "v" + String(rec.accepted_version)));
        const stTd = el("td");
        stTd.appendChild(
          el(
            "span",
            rec.is_current ? "badge badge-ok" : "badge badge-warn",
            rec.is_current ? "Current" : "Re-accept required"
          )
        );
        tr.appendChild(stTd);
        tr.appendChild(el("td", "mono", formatUtc(rec.accepted_at_unix)));

        const actTd = el("td");
        if (editable) {
          const revBtn = el("button", "btn btn-sm btn-danger", "Revoke");
          revBtn.type = "button";
          revBtn.addEventListener("click", function () {
            onRevokeAcceptance(rec.identity_id);
          });
          actTd.appendChild(revBtn);
        } else {
          actTd.appendChild(el("span", "muted", "—"));
        }
        tr.appendChild(actTd);
        frag.appendChild(tr);
      });
    }
    tbody.replaceChildren(frag);
  }

  async function onSavePolicy(ev) {
    ev.preventDefault();
    try {
      const payload = {
        enabled: Boolean(document.getElementById("sr-enabled").checked),
        require_acceptance: Boolean(document.getElementById("sr-require-accept").checked),
        require_scroll_to_bottom: Boolean(document.getElementById("sr-require-scroll").checked),
        accept_timeout_secs: Math.max(0, Number(document.getElementById("sr-timeout-secs").value) || 0),
        decline_kick_message: String(document.getElementById("sr-decline-msg").value || "").trim(),
      };
      await apiRequest("POST", "/api/rules/config", payload);
      showNotice("Server rules policy saved.", false);
      await refreshAll();
    } catch (err) {
      showNotice(err.message || "Failed to save rules policy.", true);
    }
  }

  async function onPublishVersion(ev) {
    ev.preventDefault();
    try {
      const title = String(document.getElementById("sr-doc-title").value || "").trim() || "Server Rules";
      const summary = String(document.getElementById("sr-doc-summary").value || "").trim();
      const mode = String(document.getElementById("sr-change-mode").value || "material");
      const rules = rulesState.draftRules.map(function (r, idx) {
        return {
          id: slugifyRuleId(r.id || r.title, idx),
          title: String(r.title || "").trim(),
          body: String(r.body || "").trim(),
          category: String(r.category || "general").trim(),
          required: r.required !== false,
        };
      });
      if (rules.length === 0) {
        showNotice("Add at least one rule before publishing.", true);
        return;
      }
      const res = await apiRequest("POST", "/api/rules/publish", {
        title: title,
        summary: summary,
        editorial_only: mode === "editorial",
        force_reaccept: mode === "material",
        rules: rules,
      });
      const verNum = res && res.version ? res.version.version : "?";
      const refreshed = Number(res && res.invalidated_pending_count) || 0;
      showNotice(
        "Published server rules v" +
          String(verNum) +
          (refreshed > 0 ? " (refreshed " + String(refreshed) + " pending player prompt(s))." : "."),
        false
      );
      document.getElementById("sr-doc-summary").value = "";
      rulesState.draftDirty = false;
      if (res && res.diff) {
        renderDiff(res.diff);
      }
      await refreshAll();
    } catch (err) {
      showNotice(err.message || "Failed to publish rules version.", true);
    }
  }

  async function onCompareDiff() {
    const fromVal = Number(document.getElementById("sr-diff-from").value) || 0;
    const toVal = Number(document.getElementById("sr-diff-to").value) || 0;
    if (toVal <= 0) {
      return;
    }
    try {
      const diff = await apiRequest(
        "GET",
        "/api/rules/diff?from=" + encodeURIComponent(String(fromVal)) + "&to=" + encodeURIComponent(String(toVal))
      );
      renderDiff(diff);
    } catch (err) {
      showNotice(err.message || "Failed to load diff.", true);
    }
  }

  async function onRevokeAcceptance(identityId) {
    try {
      await apiRequest("POST", "/api/rules/revoke", { identity_id: identityId });
      showNotice("Revoked acceptance for " + identityId + ".", false);
      await refreshAll();
    } catch (err) {
      showNotice(err.message || "Failed to revoke acceptance.", true);
    }
  }

  async function refreshAll() {
    try {
      const sess = await apiRequest("GET", "/api/session");
      rulesState.role = (sess && sess.role) || "viewer";
    } catch (_err) {
      return;
    }
    try {
      const status = await apiRequest("GET", "/api/rules");
      renderPolicyAndBadges(status);
      const hist = await apiRequest("GET", "/api/rules/history");
      renderHistory(hist && hist.versions);
      if (isAdminRole(rulesState.role)) {
        try {
          const acc = await apiRequest("GET", "/api/rules/acceptances");
          renderAcceptances(acc);
        } catch (_err) {
          renderAcceptances({ acceptances: [] });
        }
      } else {
        renderAcceptances({ acceptances: [] });
      }
      rulesState.loaded = true;
    } catch (err) {
      showNotice(err.message || "Could not load server rules from upstream server.", true);
    }
  }

  function mount() {
    if (rulesState.mounted) {
      return;
    }
    const nav = document.querySelector("#panel-nav nav.nav");
    const main = document.querySelector("main.main");
    if (!nav || !main) {
      return;
    }
    rulesState.mounted = true;

    const navBtn = buildNavButton();
    const auditBtn = nav.querySelector('[data-view="audit"]');
    if (auditBtn) {
      nav.insertBefore(navBtn, auditBtn);
    } else {
      nav.appendChild(navBtn);
    }

    main.appendChild(buildSection());

    // Hide our section whenever any built-in nav tab is selected.
    nav.addEventListener("click", function (ev) {
      const btn = ev.target && ev.target.closest ? ev.target.closest(".nav-btn") : null;
      if (!btn || btn.dataset.view === RULES_VIEW_ID) {
        return;
      }
      const ourSec = document.getElementById("view-" + RULES_VIEW_ID);
      if (ourSec) {
        ourSec.classList.add("hidden");
      }
      navBtn.classList.remove("active");
      navBtn.removeAttribute("aria-current");
    });
  }

  if (document.readyState === "loading") {
    document.addEventListener("DOMContentLoaded", mount);
  } else {
    mount();
  }
})();
