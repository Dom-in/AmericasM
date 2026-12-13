"use strict";

// AmericasM Admin Authorization Controls UI (F18 Two-Person Admin Approval & F20 Temporary Staff Permissions).
// Strict CSP (default-src 'self'): zero inline scripts/styles, safe textContent/replaceChildren DOM only.
// Flat industrial catalog styling via existing style.css tokens (zero gradients, zero glows).
(function () {
  const APPROVAL_ACTIONS = [
    { id: "ban_permanent", label: "Permanent ban" },
    { id: "unban", label: "Unban player" },
    { id: "mass_kick", label: "Mass kick" },
    { id: "stop_resource", label: "Stop resource" },
    { id: "upload_resource", label: "Upload resource pack" },
    { id: "console_command", label: "Console command" },
    { id: "modify_whitelist", label: "Modify whitelist" },
    { id: "modify_server_policy", label: "Modify server policy" },
    { id: "modify_admin_account", label: "Modify admin account" },
    { id: "modify_permissions", label: "Modify permissions" },
    { id: "trigger_backup", label: "Trigger backup" },
    { id: "schedule_restart", label: "Schedule restart" },
    { id: "modify_approval_policy", label: "Modify approval policy" },
  ];

  const ADMIN_INTERFACES = [
    { id: "webpanel", label: "Web Panel" },
    { id: "admin_http", label: "Admin HTTP API" },
    { id: "rcon", label: "RCON" },
    { id: "ingame_admin", label: "In-Game Admin" },
  ];

  const state = {
    currentUser: "",
    currentRole: "viewer",
    policy: null,
    proposals: [],
    audit: [],
    tempGrants: [],
    tempAudit: [],
    mounted: false,
  };

  const WEEKDAYS_UTC = [
    { bit: 1, label: "Mon" },
    { bit: 2, label: "Tue" },
    { bit: 4, label: "Wed" },
    { bit: 8, label: "Thu" },
    { bit: 16, label: "Fri" },
    { bit: 32, label: "Sat" },
    { bit: 64, label: "Sun" },
  ];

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

  function showBanner(container, message, isError) {
    if (!container) {
      return;
    }
    container.textContent = String(message);
    container.className = isError ? "error-text" : "muted";
  }

  function formatUtc(unixSecs) {
    const n = Number(unixSecs) || 0;
    if (n <= 0) {
      return "—";
    }
    try {
      return new Date(n * 1000).toISOString().replace("T", " ").slice(0, 19) + " UTC";
    } catch (_) {
      return String(n);
    }
  }

  function stateBadgeVariant(status) {
    switch (status) {
      case "pending":
        return "badge-warn";
      case "approved":
      case "executed":
        return "badge-ok";
      case "executing":
        return "badge-info";
      case "denied":
      case "execution_failed":
        return "badge-danger";
      default:
        return "badge-muted";
    }
  }

  async function apiRequest(method, path, payload) {
    const opts = {
      method: method,
      credentials: "same-origin",
      headers: { Accept: "application/json" },
    };
    if (payload !== undefined) {
      opts.headers["Content-Type"] = "application/json";
      opts.body = JSON.stringify(payload);
    }
    const resp = await window.fetch(path, opts);
    let data = {};
    try {
      data = await resp.json();
    } catch (_) {
      data = { error: "Unexpected response from server" };
    }
    return { status: resp.status, ok: resp.ok, data: data };
  }

  function parseKeyValueLines(raw) {
    const out = {};
    const lines = String(raw || "").split("\n");
    for (let i = 0; i < lines.length; i += 1) {
      const line = lines[i].trim();
      if (!line) {
        continue;
      }
      const sep = line.indexOf("=");
      if (sep <= 0) {
        continue;
      }
      const key = line.slice(0, sep).trim();
      const val = line.slice(sep + 1).trim();
      if (key) {
        out[key] = val;
      }
    }
    return out;
  }

  function buildApprovalsSection() {
    const section = el("section", "view hidden");
    section.id = "view-approvals";

    // Card 1: Dual-Control Policy Configuration (Server-Owner Opt-In)
    const policyCard = el("div", "card panel-card");
    const policyHead = el("div", "card-head toolbar");
    const policyTitles = el("div");
    policyTitles.appendChild(el("h3", "", "Two-person admin approval"));
    policyTitles.appendChild(
      el(
        "p",
        "muted",
        "Opt-in dual control for sensitive operations. Disabled by default so single-owner servers run unchanged."
      )
    );
    const policyStatusBadge = el("span", "badge badge-muted", "Disabled");
    policyStatusBadge.id = "f18-policy-badge";
    const refreshBtn = el("button", "btn", "Refresh");
    refreshBtn.type = "button";
    refreshBtn.id = "f18-refresh-btn";
    const policyActions = el("div", "action-group");
    policyActions.appendChild(policyStatusBadge);
    policyActions.appendChild(refreshBtn);
    policyHead.appendChild(policyTitles);
    policyHead.appendChild(policyActions);
    policyCard.appendChild(policyHead);

    const policyForm = el("form", "ls-form");
    policyForm.id = "f18-policy-form";
    policyForm.setAttribute("autocomplete", "off");

    const enableWrap = el("label", "inline-check");
    const enableChk = el("input");
    enableChk.type = "checkbox";
    enableChk.id = "f18-enabled";
    enableWrap.appendChild(enableChk);
    enableWrap.appendChild(
      el("span", "", "Require a second distinct admin to approve selected sensitive actions")
    );
    policyForm.appendChild(enableWrap);

    const settingsGrid = el("div", "ls-grid");
    const ttlField = el("div", "ls-field");
    const ttlLabel = el("label", "field-label", "Proposal expiration (seconds, 30 to 86400)");
    ttlLabel.setAttribute("for", "f18-ttl");
    const ttlInput = el("input", "input mono");
    ttlInput.type = "number";
    ttlInput.id = "f18-ttl";
    ttlInput.min = "30";
    ttlInput.max = "86400";
    ttlInput.value = "900";
    ttlField.appendChild(ttlLabel);
    ttlField.appendChild(ttlInput);

    const reasonField = el("div", "ls-field");
    const reasonLabel = el("label", "field-label", "Policy change reason");
    reasonLabel.setAttribute("for", "f18-policy-reason");
    const reasonInput = el("input", "input");
    reasonInput.type = "text";
    reasonInput.id = "f18-policy-reason";
    reasonInput.maxLength = 200;
    reasonInput.placeholder = "Document why dual-control policy is being updated";
    reasonField.appendChild(reasonLabel);
    reasonField.appendChild(reasonInput);

    settingsGrid.appendChild(ttlField);
    settingsGrid.appendChild(reasonField);
    policyForm.appendChild(settingsGrid);

    policyForm.appendChild(el("div", "field-label", "Protected sensitive actions"));
    const actionsGrid = el("div", "switches-grid");
    actionsGrid.id = "f18-actions-grid";
    for (let i = 0; i < APPROVAL_ACTIONS.length; i += 1) {
      const act = APPROVAL_ACTIONS[i];
      const lbl = el("label", "inline-check");
      const chk = el("input");
      chk.type = "checkbox";
      chk.dataset.f18Action = act.id;
      lbl.appendChild(chk);
      lbl.appendChild(el("span", "", act.label));
      actionsGrid.appendChild(lbl);
    }
    policyForm.appendChild(actionsGrid);

    policyForm.appendChild(el("div", "field-label", "Enforced admin interfaces"));
    const ifaceGrid = el("div", "action-group");
    ifaceGrid.id = "f18-interfaces-grid";
    for (let i = 0; i < ADMIN_INTERFACES.length; i += 1) {
      const iface = ADMIN_INTERFACES[i];
      const lbl = el("label", "inline-check");
      const chk = el("input");
      chk.type = "checkbox";
      chk.checked = true;
      chk.dataset.f18Interface = iface.id;
      lbl.appendChild(chk);
      lbl.appendChild(el("span", "", iface.label));
      ifaceGrid.appendChild(lbl);
    }
    policyForm.appendChild(ifaceGrid);

    const policyFeedback = el("p", "muted", "");
    policyFeedback.id = "f18-policy-feedback";
    policyFeedback.setAttribute("role", "status");
    const savePolicyBtn = el("button", "btn btn-primary", "Save approval policy");
    savePolicyBtn.type = "submit";
    const policyFooter = el("div", "action-group");
    policyFooter.appendChild(savePolicyBtn);
    policyForm.appendChild(policyFooter);
    policyForm.appendChild(policyFeedback);
    policyCard.appendChild(policyForm);
    section.appendChild(policyCard);

    // Card 2: Submit Proposal for Approval
    const proposeCard = el("div", "card panel-card");
    const proposeHead = el("div", "card-head");
    proposeHead.appendChild(el("h3", "", "Submit sensitive action proposal"));
    proposeHead.appendChild(
      el(
        "p",
        "muted",
        "Proposals are cryptographically bound to the exact action, target, parameters, and reason. Any mutation invalidates prior approvals."
      )
    );
    proposeCard.appendChild(proposeHead);

    const proposeForm = el("form", "ls-form");
    proposeForm.id = "f18-propose-form";
    proposeForm.setAttribute("autocomplete", "off");
    const pGrid = el("div", "ls-grid");

    const pActionField = el("div", "ls-field");
    const pActionLbl = el("label", "field-label", "Action");
    pActionLbl.setAttribute("for", "f18-propose-action");
    const pActionSel = el("select", "input");
    pActionSel.id = "f18-propose-action";
    for (let i = 0; i < APPROVAL_ACTIONS.length; i += 1) {
      const opt = el("option", "", APPROVAL_ACTIONS[i].label);
      opt.value = APPROVAL_ACTIONS[i].id;
      pActionSel.appendChild(opt);
    }
    pActionField.appendChild(pActionLbl);
    pActionField.appendChild(pActionSel);

    const pTargetField = el("div", "ls-field");
    const pTargetLbl = el("label", "field-label", "Target");
    pTargetLbl.setAttribute("for", "f18-propose-target");
    const pTargetIn = el("input", "input mono");
    pTargetIn.id = "f18-propose-target";
    pTargetIn.type = "text";
    pTargetIn.maxLength = 256;
    pTargetIn.required = true;
    pTargetIn.placeholder = "e.g. #42, cta:..., americasm-economy";
    pTargetField.appendChild(pTargetLbl);
    pTargetField.appendChild(pTargetIn);

    const pReasonField = el("div", "ls-field");
    const pReasonLbl = el("label", "field-label", "Reason");
    pReasonLbl.setAttribute("for", "f18-propose-reason");
    const pReasonIn = el("input", "input");
    pReasonIn.id = "f18-propose-reason";
    pReasonIn.type = "text";
    pReasonIn.maxLength = 512;
    pReasonIn.required = true;
    pReasonIn.placeholder = "Operational justification for second-admin review";
    pReasonField.appendChild(pReasonLbl);
    pReasonField.appendChild(pReasonIn);

    const pParamsField = el("div", "ls-field");
    const pParamsLbl = el("label", "field-label", "Parameters (key=value, one per line)");
    pParamsLbl.setAttribute("for", "f18-propose-params");
    const pParamsIn = el("textarea", "input ls-textarea mono");
    pParamsIn.id = "f18-propose-params";
    pParamsIn.rows = 3;
    pParamsIn.placeholder = "player_id=42\npermanent=true";
    pParamsField.appendChild(pParamsLbl);
    pParamsField.appendChild(pParamsIn);

    pGrid.appendChild(pActionField);
    pGrid.appendChild(pTargetField);
    pGrid.appendChild(pReasonField);
    pGrid.appendChild(pParamsField);
    proposeForm.appendChild(pGrid);

    const proposeBtn = el("button", "btn btn-primary", "Submit proposal");
    proposeBtn.type = "submit";
    const proposeFeedback = el("p", "muted", "");
    proposeFeedback.id = "f18-propose-feedback";
    proposeFeedback.setAttribute("role", "status");
    proposeForm.appendChild(proposeBtn);
    proposeForm.appendChild(proposeFeedback);
    proposeCard.appendChild(proposeForm);
    section.appendChild(proposeCard);

    // Card 3: Approval Queue Table
    const queueCard = el("div", "card");
    const queueHead = el("div", "card-head toolbar");
    const queueTitles = el("div");
    queueTitles.appendChild(el("h3", "", "Approval queue"));
    queueTitles.appendChild(
      el(
        "p",
        "muted",
        "A second distinct admin identity must approve before single-use execution. Self-approval is blocked across sessions and tokens."
      )
    );
    const queueCountBadge = el("span", "badge badge-info", "0 pending");
    queueCountBadge.id = "f18-queue-count";
    queueHead.appendChild(queueTitles);
    queueHead.appendChild(queueCountBadge);
    queueCard.appendChild(queueHead);

    const queueWrap = el("div", "table-wrap");
    const queueTable = el("table");
    const qThead = el("thead");
    const qHeadRow = el("tr");
    const qCols = [
      "Proposal & Hash",
      "Action & Target",
      "Requester",
      "Approvals",
      "Expires (UTC)",
      "State",
      "Actions",
    ];
    for (let i = 0; i < qCols.length; i += 1) {
      qHeadRow.appendChild(el("th", "", qCols[i]));
    }
    qThead.appendChild(qHeadRow);
    const qTbody = el("tbody");
    qTbody.id = "f18-queue-tbody";
    queueTable.appendChild(qThead);
    queueTable.appendChild(qTbody);
    queueWrap.appendChild(queueTable);
    queueCard.appendChild(queueWrap);
    section.appendChild(queueCard);

    // Card 4: Dual-Control Audit Trail
    const auditCard = el("div", "card");
    const auditHead = el("div", "card-head");
    auditHead.appendChild(el("h3", "", "Approval audit history"));
    auditHead.appendChild(
      el(
        "p",
        "muted",
        "Complete history of proposals, approvals, denials, blocked self-approvals, hash mismatches, and executions."
      )
    );
    auditCard.appendChild(auditHead);

    const auditWrap = el("div", "table-wrap");
    const auditTable = el("table");
    const aThead = el("thead");
    const aHeadRow = el("tr");
    const aCols = ["Time (UTC)", "Actor", "Interface", "Event", "Target", "Detail"];
    for (let i = 0; i < aCols.length; i += 1) {
      aHeadRow.appendChild(el("th", "", aCols[i]));
    }
    aThead.appendChild(aHeadRow);
    const aTbody = el("tbody");
    aTbody.id = "f18-audit-tbody";
    auditTable.appendChild(aThead);
    auditTable.appendChild(aTbody);
    auditWrap.appendChild(auditTable);
    auditCard.appendChild(auditWrap);
    section.appendChild(auditCard);

    return section;
  }

  function renderPolicy() {
    const p = state.policy;
    if (!p) {
      return;
    }
    const badge = document.getElementById("f18-policy-badge");
    if (badge) {
      badge.textContent = p.enabled ? "Dual control enabled" : "Disabled (single-owner mode)";
      badge.className = "badge " + (p.enabled ? "badge-ok" : "badge-muted");
    }
    const enableChk = document.getElementById("f18-enabled");
    if (enableChk) {
      enableChk.checked = Boolean(p.enabled);
    }
    const ttlInput = document.getElementById("f18-ttl");
    if (ttlInput && p.default_ttl_secs) {
      ttlInput.value = String(p.default_ttl_secs);
    }
    const reqSet = new Set(Array.isArray(p.required_actions) ? p.required_actions : []);
    const actBoxes = document.querySelectorAll("[data-f18-action]");
    for (let i = 0; i < actBoxes.length; i += 1) {
      actBoxes[i].checked = reqSet.has(actBoxes[i].dataset.f18Action);
    }
    const ifaceSet = new Set(Array.isArray(p.enforced_interfaces) ? p.enforced_interfaces : []);
    const ifaceBoxes = document.querySelectorAll("[data-f18-interface]");
    for (let i = 0; i < ifaceBoxes.length; i += 1) {
      ifaceBoxes[i].checked = ifaceSet.has(ifaceBoxes[i].dataset.f18Interface);
    }
  }

  function canonicalName(name) {
    const norm = String(name || "").trim().toLowerCase();
    return norm === "superadmin" ? "owner" : norm;
  }

  function renderQueue() {
    const tbody = document.getElementById("f18-queue-tbody");
    const countBadge = document.getElementById("f18-queue-count");
    if (!tbody) {
      return;
    }
    const list = Array.isArray(state.proposals) ? state.proposals : [];
    const pendingCount = list.filter(function (item) {
      return item.state === "pending" || item.state === "approved";
    }).length;
    if (countBadge) {
      countBadge.textContent = pendingCount + " active";
    }
    const navPill = document.getElementById("nav-approvals-count");
    if (navPill) {
      navPill.textContent = String(pendingCount);
    }
    if (list.length === 0) {
      const tr = el("tr");
      const td = el("td", "empty", "No approval proposals recorded.");
      td.colSpan = 7;
      tr.appendChild(td);
      tbody.replaceChildren(tr);
      return;
    }

    const me = canonicalName(state.currentUser);
    const rows = [];
    for (let i = 0; i < list.length; i += 1) {
      const item = list[i];
      const tr = el("tr");

      const idCell = el("td");
      idCell.appendChild(el("div", "mono", item.id || ""));
      const hashFull = String(item.proposal_hash || "");
      const hashLine = el("div", "muted mono", hashFull ? "sha/b3: " + hashFull.slice(0, 14) + "…" : "");
      hashLine.title = hashFull;
      idCell.appendChild(hashLine);
      tr.appendChild(idCell);

      const actionCell = el("td");
      actionCell.appendChild(el("div", "", (item.action || "") + " -> " + (item.target || "")));
      if (item.reason) {
        actionCell.appendChild(el("div", "muted", item.reason));
      }
      tr.appendChild(actionCell);

      const reqCell = el("td");
      reqCell.appendChild(el("div", "", item.requester || ""));
      reqCell.appendChild(el("div", "muted", item.requester_interface || ""));
      tr.appendChild(reqCell);

      const approvals = Array.isArray(item.approvals) ? item.approvals : [];
      const apprCell = el("td");
      apprCell.appendChild(
        el("div", "mono", approvals.length + " / " + (item.required_approvals || 1))
      );
      if (approvals.length > 0) {
        const names = approvals
          .map(function (a) {
            return a.approver;
          })
          .join(", ");
        apprCell.appendChild(el("div", "muted", names));
      }
      tr.appendChild(apprCell);

      tr.appendChild(el("td", "mono", formatUtc(item.expires_unix_secs)));

      const stCell = el("td");
      stCell.appendChild(el("span", "badge " + stateBadgeVariant(item.state), item.state || "unknown"));
      if (item.feedback) {
        stCell.appendChild(el("div", "muted", item.feedback));
      }
      tr.appendChild(stCell);

      const actCell = el("td");
      const btnGroup = el("div", "action-group");
      const isRequester = canonicalName(item.requester) === me;

      if (item.state === "pending") {
        if (!isRequester) {
          const approveBtn = el("button", "btn btn-primary btn-sm", "Approve");
          approveBtn.type = "button";
          approveBtn.addEventListener("click", function () {
            handleApprove(item.id, item.proposal_hash);
          });
          btnGroup.appendChild(approveBtn);

          const denyBtn = el("button", "btn btn-danger btn-sm", "Deny");
          denyBtn.type = "button";
          denyBtn.addEventListener("click", function () {
            handleDeny(item.id);
          });
          btnGroup.appendChild(denyBtn);
        } else {
          btnGroup.appendChild(el("span", "badge badge-muted", "Awaiting 2nd admin"));
        }
        if (isRequester || state.currentRole === "superadmin") {
          const cancelBtn = el("button", "btn btn-sm", "Cancel");
          cancelBtn.type = "button";
          cancelBtn.addEventListener("click", function () {
            handleCancel(item.id);
          });
          btnGroup.appendChild(cancelBtn);
        }
      } else if (item.state === "approved") {
        const execBtn = el("button", "btn btn-primary btn-sm", "Execute once");
        execBtn.type = "button";
        execBtn.addEventListener("click", function () {
          handleExecute(item.id, item.proposal_hash);
        });
        btnGroup.appendChild(execBtn);

        if (isRequester || state.currentRole === "superadmin") {
          const cancelBtn = el("button", "btn btn-sm", "Cancel");
          cancelBtn.type = "button";
          cancelBtn.addEventListener("click", function () {
            handleCancel(item.id);
          });
          btnGroup.appendChild(cancelBtn);
        }
      } else {
        btnGroup.appendChild(el("span", "muted", "Closed"));
      }
      actCell.appendChild(btnGroup);
      tr.appendChild(actCell);
      rows.push(tr);
    }
    tbody.replaceChildren.apply(tbody, rows);
  }

  function renderAudit() {
    const tbody = document.getElementById("f18-audit-tbody");
    if (!tbody) {
      return;
    }
    const rowsData = Array.isArray(state.audit) ? state.audit : [];
    if (rowsData.length === 0) {
      const tr = el("tr");
      const td = el("td", "empty", "No dual-control audit events recorded yet.");
      td.colSpan = 6;
      tr.appendChild(td);
      tbody.replaceChildren(tr);
      return;
    }
    const rows = [];
    for (let i = 0; i < rowsData.length; i += 1) {
      const ev = rowsData[i];
      const tr = el("tr");
      tr.appendChild(el("td", "mono", formatUtc(ev.unix_secs)));
      tr.appendChild(el("td", "", ev.actor || ""));
      tr.appendChild(el("td", "mono", ev.interface || ""));
      tr.appendChild(el("td", "mono", ev.action || ""));
      tr.appendChild(el("td", "mono", ev.target || ""));
      tr.appendChild(el("td", "", ev.detail || ""));
      rows.push(tr);
    }
    tbody.replaceChildren.apply(tbody, rows);
  }

  async function refreshAll() {
    const sessionRes = await apiRequest("GET", "/api/session");
    if (sessionRes.ok && sessionRes.data) {
      state.currentUser = sessionRes.data.username || "";
      state.currentRole = sessionRes.data.role || "viewer";
    }
    const polRes = await apiRequest("GET", "/api/approvals/policy");
    if (polRes.ok && polRes.data) {
      state.policy = polRes.data;
      renderPolicy();
    }
    const listRes = await apiRequest("GET", "/api/approvals");
    if (listRes.ok && Array.isArray(listRes.data)) {
      state.proposals = listRes.data;
      renderQueue();
    }
    const auditRes = await apiRequest("GET", "/api/approvals/audit");
    if (auditRes.ok && Array.isArray(auditRes.data)) {
      state.audit = auditRes.data;
      renderAudit();
    }
  }

  async function handlePolicySubmit(ev) {
    ev.preventDefault();
    const feedback = document.getElementById("f18-policy-feedback");
    const enabled = Boolean(document.getElementById("f18-enabled").checked);
    const ttl = Number(document.getElementById("f18-ttl").value) || 900;
    const reason = (document.getElementById("f18-policy-reason").value || "").trim() || "Updated via WebPanel";

    const actions = [];
    const actBoxes = document.querySelectorAll("[data-f18-action]");
    for (let i = 0; i < actBoxes.length; i += 1) {
      if (actBoxes[i].checked) {
        actions.push(actBoxes[i].dataset.f18Action);
      }
    }
    const interfaces = [];
    const ifaceBoxes = document.querySelectorAll("[data-f18-interface]");
    for (let i = 0; i < ifaceBoxes.length; i += 1) {
      if (ifaceBoxes[i].checked) {
        interfaces.push(ifaceBoxes[i].dataset.f18Interface);
      }
    }

    const res = await apiRequest("POST", "/api/approvals/policy", {
      enabled: enabled,
      default_ttl_secs: ttl,
      required_actions: actions.join(","),
      enforced_interfaces: interfaces.join(","),
      reason: reason,
    });
    if (res.status === 202 && res.data && res.data.proposal) {
      showBanner(
        feedback,
        "Weakening an active dual-control policy requires a second admin's approval. Proposal " +
          res.data.proposal.id +
          " queued.",
        false
      );
    } else if (res.ok) {
      showBanner(feedback, "Approval policy saved.", false);
    } else {
      showBanner(feedback, (res.data && res.data.error) || "Failed to save policy.", true);
    }
    await refreshAll();
  }

  async function handleProposeSubmit(ev) {
    ev.preventDefault();
    const feedback = document.getElementById("f18-propose-feedback");
    const action = document.getElementById("f18-propose-action").value;
    const target = (document.getElementById("f18-propose-target").value || "").trim();
    const reason = (document.getElementById("f18-propose-reason").value || "").trim();
    const params = parseKeyValueLines(document.getElementById("f18-propose-params").value);

    const res = await apiRequest("POST", "/api/approvals/propose", {
      action: action,
      target: target,
      reason: reason,
      params: params,
    });
    if (res.status === 202 && res.data && res.data.proposal) {
      showBanner(
        feedback,
        "Proposal " +
          res.data.proposal.id +
          " queued (hash " +
          String(res.data.proposal.proposal_hash || "").slice(0, 12) +
          "). Awaiting second distinct admin approval.",
        false
      );
    } else if (res.ok && res.data && res.data.status === "execute_directly") {
      showBanner(
        feedback,
        "Dual control is disabled or does not require approval for this action; operation may execute directly.",
        false
      );
    } else {
      showBanner(feedback, (res.data && res.data.error) || "Failed to submit proposal.", true);
    }
    await refreshAll();
  }

  async function handleApprove(proposalId, proposalHash) {
    const feedback = document.getElementById("f18-propose-feedback");
    const res = await apiRequest("POST", "/api/approvals/approve", {
      proposal_id: proposalId,
      proposal_hash: proposalHash,
      note: "Approved via WebPanel",
    });
    if (res.ok) {
      showBanner(feedback, "Proposal " + proposalId + " approved.", false);
    } else {
      showBanner(feedback, (res.data && res.data.error) || "Approval rejected.", true);
    }
    await refreshAll();
  }

  async function handleDeny(proposalId) {
    const feedback = document.getElementById("f18-propose-feedback");
    const res = await apiRequest("POST", "/api/approvals/deny", {
      proposal_id: proposalId,
      reason: "Denied via WebPanel",
    });
    if (res.ok) {
      showBanner(feedback, "Proposal " + proposalId + " denied.", false);
    } else {
      showBanner(feedback, (res.data && res.data.error) || "Failed to deny proposal.", true);
    }
    await refreshAll();
  }

  async function handleCancel(proposalId) {
    const feedback = document.getElementById("f18-propose-feedback");
    const res = await apiRequest("POST", "/api/approvals/cancel", {
      proposal_id: proposalId,
      reason: "Cancelled via WebPanel",
    });
    if (res.ok) {
      showBanner(feedback, "Proposal " + proposalId + " cancelled.", false);
    } else {
      showBanner(feedback, (res.data && res.data.error) || "Failed to cancel proposal.", true);
    }
    await refreshAll();
  }

  async function handleExecute(proposalId, proposalHash) {
    const feedback = document.getElementById("f18-propose-feedback");
    const res = await apiRequest("POST", "/api/approvals/execute", {
      proposal_id: proposalId,
      proposal_hash: proposalHash,
    });
    if (res.ok) {
      showBanner(feedback, "Proposal " + proposalId + " executed once and closed.", false);
    } else {
      showBanner(feedback, (res.data && res.data.error) || "Execution rejected.", true);
    }
    await refreshAll();
  }

  function tempBadgeVariant(status) {
    switch (status) {
      case "active":
        return "badge-ok";
      case "scheduled":
      case "off_shift":
        return "badge-warn";
      case "revoked":
        return "badge-danger";
      default:
        return "badge-muted";
    }
  }

  function toUtcIsoInput(unixSecs) {
    try {
      return new Date(unixSecs * 1000).toISOString().slice(0, 19) + "Z";
    } catch (_) {
      return "";
    }
  }

  function parseUtcTimestampInput(raw) {
    const s = String(raw || "").trim();
    if (!s) {
      return 0;
    }
    if (/^\d+$/.test(s)) {
      return Number(s);
    }
    const ms = Date.parse(s);
    return Number.isFinite(ms) && ms > 0 ? Math.floor(ms / 1000) : 0;
  }

  function buildTempPermsSection() {
    const section = el("section", "view hidden");
    section.id = "view-temp-perms";

    // Card 1: Grant Temporary Staff Role or Permission
    const grantCard = el("div", "card panel-card");
    const grantHead = el("div", "card-head toolbar");
    const grantTitles = el("div");
    grantTitles.appendChild(el("h3", "", "Temporary staff permissions"));
    grantTitles.appendChild(
      el(
        "p",
        "muted",
        "Issue time-limited roles or individual permissions with UTC start/end timestamps and optional recurring UTC shifts. Grants expire automatically mid-session without logout."
      )
    );
    const refreshTempBtn = el("button", "btn", "Refresh");
    refreshTempBtn.type = "button";
    refreshTempBtn.id = "f20-refresh-btn";
    grantHead.appendChild(grantTitles);
    grantHead.appendChild(refreshTempBtn);
    grantCard.appendChild(grantHead);

    const form = el("form", "ls-form");
    form.id = "f20-grant-form";
    form.setAttribute("autocomplete", "off");
    const grid = el("div", "ls-grid");

    const granteeField = el("div", "ls-field");
    const granteeLbl = el("label", "field-label", "Staff username or Ed25519 identity");
    granteeLbl.setAttribute("for", "f20-grantee");
    const granteeIn = el("input", "input mono");
    granteeIn.id = "f20-grantee";
    granteeIn.type = "text";
    granteeIn.maxLength = 128;
    granteeIn.required = true;
    granteeIn.placeholder = "e.g. mod_alex or cta:0123abcd...";
    granteeField.appendChild(granteeLbl);
    granteeField.appendChild(granteeIn);

    const kindField = el("div", "ls-field");
    const kindLbl = el("label", "field-label", "Grant type");
    kindLbl.setAttribute("for", "f20-kind");
    const kindSel = el("select", "input");
    kindSel.id = "f20-kind";
    const optRole = el("option", "", "Temporary role");
    optRole.value = "role";
    const optPerm = el("option", "", "Individual permission");
    optPerm.value = "perm";
    kindSel.appendChild(optRole);
    kindSel.appendChild(optPerm);
    kindField.appendChild(kindLbl);
    kindField.appendChild(kindSel);

    const roleField = el("div", "ls-field");
    roleField.id = "f20-role-wrap";
    const roleLbl = el("label", "field-label", "Temporary role (Owner/Superadmin cannot be granted temporarily)");
    roleLbl.setAttribute("for", "f20-role-val");
    const roleSel = el("select", "input");
    roleSel.id = "f20-role-val";
    const tempRoles = [
      { v: "viewer", t: "Viewer (read only)" },
      { v: "moderator", t: "Moderator (moderation & announcements)" },
      { v: "admin", t: "Admin (resources, logs & settings)" },
    ];
    for (let i = 0; i < tempRoles.length; i += 1) {
      const o = el("option", "", tempRoles[i].t);
      o.value = tempRoles[i].v;
      if (tempRoles[i].v === "moderator") {
        o.selected = true;
      }
      roleSel.appendChild(o);
    }
    roleField.appendChild(roleLbl);
    roleField.appendChild(roleSel);

    const permField = el("div", "ls-field hidden");
    permField.id = "f20-perm-wrap";
    const permLbl = el("label", "field-label", "Individual ACE permission object");
    permLbl.setAttribute("for", "f20-perm-val");
    const permIn = el("input", "input mono");
    permIn.id = "f20-perm-val";
    permIn.type = "text";
    permIn.maxLength = 128;
    permIn.placeholder = "e.g. command.kick, command.warn, admin.resmon";
    permField.appendChild(permLbl);
    permField.appendChild(permIn);

    const nowSec = Math.floor(Date.now() / 1000);
    const startField = el("div", "ls-field");
    const startLbl = el("label", "field-label", "Start time (UTC ISO-8601 or Unix seconds)");
    startLbl.setAttribute("for", "f20-start");
    const startIn = el("input", "input mono");
    startIn.id = "f20-start";
    startIn.type = "text";
    startIn.required = true;
    startIn.value = toUtcIsoInput(nowSec);
    startField.appendChild(startLbl);
    startField.appendChild(startIn);

    const endField = el("div", "ls-field");
    const endLbl = el("label", "field-label", "End time (UTC ISO-8601 or Unix seconds, max 30 days)");
    endLbl.setAttribute("for", "f20-end");
    const endIn = el("input", "input mono");
    endIn.id = "f20-end";
    endIn.type = "text";
    endIn.required = true;
    endIn.value = toUtcIsoInput(nowSec + 7200);
    endField.appendChild(endLbl);
    endField.appendChild(endIn);

    const reasonField = el("div", "ls-field");
    const reasonLbl = el("label", "field-label", "Reason");
    reasonLbl.setAttribute("for", "f20-reason");
    const reasonIn = el("input", "input");
    reasonIn.id = "f20-reason";
    reasonIn.type = "text";
    reasonIn.maxLength = 256;
    reasonIn.required = true;
    reasonIn.placeholder = "e.g. Weekend tournament moderation shift";
    reasonField.appendChild(reasonLbl);
    reasonField.appendChild(reasonIn);

    grid.appendChild(granteeField);
    grid.appendChild(kindField);
    grid.appendChild(roleField);
    grid.appendChild(permField);
    grid.appendChild(startField);
    grid.appendChild(endField);
    grid.appendChild(reasonField);
    form.appendChild(grid);

    // Quick UTC duration preset buttons
    const presetRow = el("div", "action-group");
    presetRow.appendChild(el("span", "muted", "Quick duration from now:"));
    const presets = [
      { label: "+30 min", secs: 1800 },
      { label: "+2 hours", secs: 7200 },
      { label: "+8 hours", secs: 28800 },
      { label: "+7 days", secs: 604800 },
    ];
    for (let i = 0; i < presets.length; i += 1) {
      const p = presets[i];
      const b = el("button", "btn btn-sm", p.label);
      b.type = "button";
      b.addEventListener("click", function () {
        const cur = Math.floor(Date.now() / 1000);
        startIn.value = toUtcIsoInput(cur);
        endIn.value = toUtcIsoInput(cur + p.secs);
      });
      presetRow.appendChild(b);
    }
    form.appendChild(presetRow);

    // Optional recurring UTC shift section
    const shiftCheckWrap = el("label", "inline-check");
    const shiftChk = el("input");
    shiftChk.type = "checkbox";
    shiftChk.id = "f20-shift-enabled";
    shiftCheckWrap.appendChild(shiftChk);
    shiftCheckWrap.appendChild(el("span", "", "Restrict to recurring UTC staff shift hours"));
    form.appendChild(shiftCheckWrap);

    const shiftPanel = el("div", "ls-grid hidden");
    shiftPanel.id = "f20-shift-panel";

    const daysField = el("div", "ls-field");
    daysField.appendChild(el("div", "field-label", "Shift days (UTC)"));
    const daysRow = el("div", "action-group");
    for (let i = 0; i < WEEKDAYS_UTC.length; i += 1) {
      const d = WEEKDAYS_UTC[i];
      const lbl = el("label", "inline-check");
      const box = el("input");
      box.type = "checkbox";
      box.dataset.f20DayBit = String(d.bit);
      box.checked = i < 5;
      lbl.appendChild(box);
      lbl.appendChild(el("span", "", d.label));
      daysRow.appendChild(lbl);
    }
    daysField.appendChild(daysRow);

    const hoursField = el("div", "ls-field");
    hoursField.appendChild(el("div", "field-label", "Shift window (HH:MM UTC; overnight supported)"));
    const hoursRow = el("div", "action-group");
    const shiftStartIn = el("input", "input mono");
    shiftStartIn.id = "f20-shift-start";
    shiftStartIn.type = "text";
    shiftStartIn.value = "14:00";
    shiftStartIn.maxLength = 5;
    shiftStartIn.setAttribute("aria-label", "Shift start UTC HH:MM");
    const shiftEndIn = el("input", "input mono");
    shiftEndIn.id = "f20-shift-end";
    shiftEndIn.type = "text";
    shiftEndIn.value = "22:00";
    shiftEndIn.maxLength = 5;
    shiftEndIn.setAttribute("aria-label", "Shift end UTC HH:MM");
    hoursRow.appendChild(shiftStartIn);
    hoursRow.appendChild(el("span", "muted", "to"));
    hoursRow.appendChild(shiftEndIn);
    hoursField.appendChild(hoursRow);

    shiftPanel.appendChild(daysField);
    shiftPanel.appendChild(hoursField);
    form.appendChild(shiftPanel);

    const submitBtn = el("button", "btn btn-primary", "Grant temporary access");
    submitBtn.type = "submit";
    const feedback = el("p", "muted", "");
    feedback.id = "f20-grant-feedback";
    feedback.setAttribute("role", "status");
    form.appendChild(submitBtn);
    form.appendChild(feedback);

    kindSel.addEventListener("change", function () {
      const isPerm = kindSel.value === "perm";
      roleField.classList.toggle("hidden", isPerm);
      permField.classList.toggle("hidden", !isPerm);
    });
    shiftChk.addEventListener("change", function () {
      shiftPanel.classList.toggle("hidden", !shiftChk.checked);
    });

    grantCard.appendChild(form);
    section.appendChild(grantCard);

    // Card 2: Active & Scheduled Temporary Grants Table
    const tableCard = el("div", "card");
    const tableHead = el("div", "card-head toolbar");
    const tableTitles = el("div");
    tableTitles.appendChild(el("h3", "", "Temporary grants"));
    tableTitles.appendChild(
      el(
        "p",
        "muted",
        "Permissions are rechecked on every action at live UTC time. Revoking takes effect immediately without requiring logout."
      )
    );
    const activeBadge = el("span", "badge badge-info", "0 active");
    activeBadge.id = "f20-active-count";
    tableHead.appendChild(tableTitles);
    tableHead.appendChild(activeBadge);
    tableCard.appendChild(tableHead);

    const tableWrap = el("div", "table-wrap");
    const table = el("table");
    const thead = el("thead");
    const headRow = el("tr");
    const cols = ["Grantee", "Grant", "UTC Window", "Shift", "Status", "Granted By", "Actions"];
    for (let i = 0; i < cols.length; i += 1) {
      headRow.appendChild(el("th", "", cols[i]));
    }
    thead.appendChild(headRow);
    const tbody = el("tbody");
    tbody.id = "f20-grants-tbody";
    table.appendChild(thead);
    table.appendChild(tbody);
    tableWrap.appendChild(table);
    tableCard.appendChild(tableWrap);
    section.appendChild(tableCard);

    // Card 3: Temporary Permissions Audit Log
    const auditCard = el("div", "card");
    const auditHead = el("div", "card-head");
    auditHead.appendChild(el("h3", "", "Temporary permission audit history"));
    auditHead.appendChild(
      el(
        "p",
        "muted",
        "Records temporary grants, automatic expirations, immediate revocations, and blocked privilege-escalation attempts."
      )
    );
    auditCard.appendChild(auditHead);
    const auditWrap = el("div", "table-wrap");
    const auditTable = el("table");
    const aThead = el("thead");
    const aHeadRow = el("tr");
    const aCols = ["Time (UTC)", "Actor", "Event", "Target", "Detail"];
    for (let i = 0; i < aCols.length; i += 1) {
      aHeadRow.appendChild(el("th", "", aCols[i]));
    }
    aThead.appendChild(aHeadRow);
    const aTbody = el("tbody");
    aTbody.id = "f20-audit-tbody";
    auditTable.appendChild(aThead);
    auditTable.appendChild(aTbody);
    auditWrap.appendChild(auditTable);
    auditCard.appendChild(auditWrap);
    section.appendChild(auditCard);

    return section;
  }

  function renderTempGrants() {
    const tbody = document.getElementById("f20-grants-tbody");
    const badge = document.getElementById("f20-active-count");
    if (!tbody) {
      return;
    }
    const list = Array.isArray(state.tempGrants) ? state.tempGrants : [];
    const activeCount = list.filter(function (g) {
      return g.status === "active";
    }).length;
    if (badge) {
      badge.textContent = activeCount + " active";
    }
    const navPill = document.getElementById("nav-temp-perms-count");
    if (navPill) {
      navPill.textContent = String(activeCount);
    }
    if (list.length === 0) {
      const tr = el("tr");
      const td = el("td", "empty", "No temporary staff permissions configured.");
      td.colSpan = 7;
      tr.appendChild(td);
      tbody.replaceChildren(tr);
      return;
    }
    const rows = [];
    for (let i = 0; i < list.length; i += 1) {
      const g = list[i];
      const tr = el("tr");

      const granteeCell = el("td");
      granteeCell.appendChild(el("div", "mono", g.grantee || ""));
      if (g.reason) {
        granteeCell.appendChild(el("div", "muted", g.reason));
      }
      tr.appendChild(granteeCell);

      tr.appendChild(el("td", "mono", (g.kind || "") + ": " + (g.value || "")));

      const winCell = el("td");
      winCell.appendChild(el("div", "mono", formatUtc(g.starts_at_unix_secs)));
      winCell.appendChild(el("div", "muted mono", "to " + formatUtc(g.ends_at_unix_secs)));
      tr.appendChild(winCell);

      tr.appendChild(el("td", "mono", g.recurring_shift || "Always in window"));

      const stCell = el("td");
      stCell.appendChild(el("span", "badge " + tempBadgeVariant(g.status), g.status || "unknown"));
      if (g.revoke_reason) {
        stCell.appendChild(el("div", "muted", g.revoke_reason));
      }
      tr.appendChild(stCell);

      tr.appendChild(el("td", "", g.granted_by || ""));

      const actCell = el("td");
      if (g.status === "active" || g.status === "scheduled" || g.status === "off_shift") {
        const revBtn = el("button", "btn btn-danger btn-sm", "Revoke now");
        revBtn.type = "button";
        revBtn.addEventListener("click", function () {
          handleTempRevoke(g.id);
        });
        actCell.appendChild(revBtn);
      } else {
        actCell.appendChild(el("span", "muted", "Ended"));
      }
      tr.appendChild(actCell);
      rows.push(tr);
    }
    tbody.replaceChildren.apply(tbody, rows);
  }

  function renderTempAudit() {
    const tbody = document.getElementById("f20-audit-tbody");
    if (!tbody) {
      return;
    }
    const list = Array.isArray(state.tempAudit) ? state.tempAudit : [];
    if (list.length === 0) {
      const tr = el("tr");
      const td = el("td", "empty", "No temporary permission audit events yet.");
      td.colSpan = 5;
      tr.appendChild(td);
      tbody.replaceChildren(tr);
      return;
    }
    const rows = [];
    for (let i = 0; i < list.length; i += 1) {
      const ev = list[i];
      const tr = el("tr");
      tr.appendChild(el("td", "mono", formatUtc(ev.unix_secs)));
      tr.appendChild(el("td", "", ev.actor || ""));
      tr.appendChild(el("td", "mono", ev.action || ""));
      tr.appendChild(el("td", "mono", ev.target || ""));
      tr.appendChild(el("td", "", ev.detail || ""));
      rows.push(tr);
    }
    tbody.replaceChildren.apply(tbody, rows);
  }

  async function refreshTempPerms() {
    const grantsRes = await apiRequest("GET", "/api/temp-permissions");
    if (grantsRes.ok && Array.isArray(grantsRes.data)) {
      state.tempGrants = grantsRes.data;
      renderTempGrants();
    }
    const auditRes = await apiRequest("GET", "/api/temp-permissions/audit");
    if (auditRes.ok && Array.isArray(auditRes.data)) {
      state.tempAudit = auditRes.data;
      renderTempAudit();
    }
  }

  async function handleTempGrantSubmit(ev) {
    ev.preventDefault();
    const feedback = document.getElementById("f20-grant-feedback");
    const grantee = (document.getElementById("f20-grantee").value || "").trim();
    const kind = document.getElementById("f20-kind").value;
    const value =
      kind === "perm"
        ? (document.getElementById("f20-perm-val").value || "").trim()
        : document.getElementById("f20-role-val").value;
    const startsAt = parseUtcTimestampInput(document.getElementById("f20-start").value);
    const endsAt = parseUtcTimestampInput(document.getElementById("f20-end").value);
    const reason = (document.getElementById("f20-reason").value || "").trim();

    if (!startsAt || !endsAt || endsAt <= startsAt) {
      showBanner(feedback, "Provide valid UTC start and end timestamps (end after start).", true);
      return;
    }
    const payload = {
      grantee: grantee,
      kind: kind,
      value: value,
      starts_at_unix_secs: startsAt,
      ends_at_unix_secs: endsAt,
      reason: reason,
    };
    if (document.getElementById("f20-shift-enabled").checked) {
      let mask = 0;
      const dayBoxes = document.querySelectorAll("[data-f20-day-bit]");
      for (let i = 0; i < dayBoxes.length; i += 1) {
        if (dayBoxes[i].checked) {
          mask |= Number(dayBoxes[i].dataset.f20DayBit) || 0;
        }
      }
      payload.shift_days_mask = mask;
      payload.shift_start_hhmm = (document.getElementById("f20-shift-start").value || "").trim();
      payload.shift_end_hhmm = (document.getElementById("f20-shift-end").value || "").trim();
    }

    const res = await apiRequest("POST", "/api/temp-permissions/grant", payload);
    if (res.ok) {
      showBanner(feedback, "Temporary access granted (" + (res.data.grant_id || "ok") + ").", false);
    } else {
      showBanner(feedback, (res.data && res.data.error) || "Grant rejected.", true);
    }
    await refreshTempPerms();
  }

  async function handleTempRevoke(grantId) {
    const feedback = document.getElementById("f20-grant-feedback");
    const res = await apiRequest("POST", "/api/temp-permissions/revoke", {
      grant_id: grantId,
      reason: "Revoked immediately via WebPanel",
    });
    if (res.ok) {
      showBanner(feedback, "Temporary grant " + grantId + " revoked immediately.", false);
    } else {
      showBanner(feedback, (res.data && res.data.error) || "Revocation rejected.", true);
    }
    await refreshTempPerms();
  }

  function activateView(section, navBtn) {
    const allViews = document.querySelectorAll("section.view");
    for (let i = 0; i < allViews.length; i += 1) {
      allViews[i].classList.add("hidden");
    }
    const allBtns = document.querySelectorAll(".nav-btn");
    for (let i = 0; i < allBtns.length; i += 1) {
      allBtns[i].classList.remove("active");
      allBtns[i].removeAttribute("aria-current");
    }
    section.classList.remove("hidden");
    navBtn.classList.add("active");
    navBtn.setAttribute("aria-current", "page");
  }

  function mountIfReady() {
    if (state.mounted) {
      return;
    }
    const nav = document.querySelector("#panel-nav .nav");
    const main = document.querySelector("main.main");
    if (!nav || !main) {
      return;
    }
    state.mounted = true;

    const navBtn = el("button", "nav-btn");
    navBtn.type = "button";
    navBtn.dataset.view = "approvals";
    navBtn.id = "nav-approvals-btn";
    navBtn.appendChild(el("span", "nav-label", "Approvals"));
    const pill = el("span", "nav-pill", "0");
    pill.id = "nav-approvals-count";
    navBtn.appendChild(pill);
    nav.appendChild(navBtn);

    const tempNavBtn = el("button", "nav-btn");
    tempNavBtn.type = "button";
    tempNavBtn.dataset.view = "temp-perms";
    tempNavBtn.id = "nav-temp-perms-btn";
    tempNavBtn.appendChild(el("span", "nav-label", "Temp staff"));
    const tempPill = el("span", "nav-pill", "0");
    tempPill.id = "nav-temp-perms-count";
    tempNavBtn.appendChild(tempPill);
    nav.appendChild(tempNavBtn);

    const section = buildApprovalsSection();
    main.appendChild(section);
    const tempSection = buildTempPermsSection();
    main.appendChild(tempSection);

    navBtn.addEventListener("click", function () {
      activateView(section, navBtn);
      refreshAll();
    });
    tempNavBtn.addEventListener("click", function () {
      activateView(tempSection, tempNavBtn);
      refreshTempPerms();
    });

    document.getElementById("f18-policy-form").addEventListener("submit", handlePolicySubmit);
    document.getElementById("f18-propose-form").addEventListener("submit", handleProposeSubmit);
    document.getElementById("f18-refresh-btn").addEventListener("click", refreshAll);
    document.getElementById("f20-grant-form").addEventListener("submit", handleTempGrantSubmit);
    document.getElementById("f20-refresh-btn").addEventListener("click", refreshTempPerms);
  }

  if (document.readyState === "loading") {
    document.addEventListener("DOMContentLoaded", mountIfReady);
  } else {
    mountIfReady();
  }
})();
