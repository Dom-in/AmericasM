-- Weapon wheel: hold Tab (rebindable), point at an entry, let go to draw it; or tap Tab and click.
-- Lists what GetOwnedWeapons returns (owned weapons, then owned gadgets: a new player has none);
-- SelectWeapon draws the pick, which everyone nearby sees. The centre puts the hands away.
-- Lifecycle guarantees (U19):
--   * Buffer the latest open request until the NUI page acknowledges `ready`.
--   * Grant NUI focus ONLY after the page acknowledges `rendered` for the active `seq`.
--   * Cancel unrendered opens on early release (`-weaponwheel`), timeout, or resource stop.
--   * Never steal focus when another NUI already owns focus.

local wheelOpen = false
local uiReady = false
local focusOwned = false
local openSeq = 0
local renderedSeq = 0
local pendingOpen = nil
local entries = {}
-- When the wheel last closed. The Tab release that picked an entry can reach the game as a fresh
-- press once the wheel lets go of the keyboard, which opened the wheel again straight away.
local closedAt = -1000000
local REOPEN_GUARD_MS = 350
local RENDER_ACK_TIMEOUT_MS = 500
local MAX_TRACE_EVENTS = 64
local trace = {}

local GADGET_ICONS = {
    ["Binoculars"] = "binoculars",
    ["Fishing rod"] = "rod",
    ["Flashlight"] = "flashlight",
}

local function nowMs()
    if type(GetGameTimer) == "function" then
        local ok, t = pcall(GetGameTimer)
        if ok and type(t) == "number" then
            return t
        end
    end
    if type(os) == "table" and type(os.clock) == "function" then
        return math.floor(os.clock() * 1000)
    end
    if type(os) == "table" and type(os.time) == "function" then
        return os.time() * 1000
    end
    return 0
end

local function recordTrace(event, seq, detail)
    trace[#trace + 1] = {
        t = nowMs(),
        event = event,
        seq = seq or openSeq,
        detail = detail or "",
    }
    if #trace > MAX_TRACE_EVENTS then
        table.remove(trace, 1)
    end
end

local function otherNuiOwnsFocus()
    if focusOwned then
        return false
    end
    if type(IsNuiFocused) == "function" then
        local ok, focused = pcall(IsNuiFocused)
        if ok and focused == true then
            return true
        end
    end
    if type(GlobalState) == "table" then
        local owner = GlobalState.nui_focus_owner
        if type(owner) == "string" and owner ~= "" and owner ~= "americasm-weaponwheel" then
            return true
        end
    end
    return false
end

local function releaseFocus(reason)
    local hadFocus = focusOwned
    focusOwned = false
    if type(SetNuiFocus) == "function" and (hadFocus or reason == "resource_stop" or reason == "timeout_close") then
        pcall(SetNuiFocus, false, false)
    end
    if hadFocus or reason == "resource_stop" or reason == "timeout_close" then
        recordTrace("focus_release", openSeq, reason)
    end
end

-- Wheel entries from the game's list: weapons named by group ("Pistol 2" when there are more),
-- gadgets by their own name, capped so the gadgets always fit.
local function buildEntries()
    local owned = {}
    if type(GetOwnedWeapons) == "function" then
        local ok, list = pcall(GetOwnedWeapons)
        if ok and type(list) == "table" then
            owned = list
        end
    end
    local weapons, gadgets, perGroup = {}, {}, {}
    for _, w in ipairs(owned) do
        if type(w) == "table" and type(w.hash) == "number" then
            if w.group == "gadget" then
                gadgets[#gadgets + 1] = w
            else
                weapons[#weapons + 1] = w
                perGroup[w.group] = (perGroup[w.group] or 0) + 1
            end
        end
    end
    local maxWeapons = math.max(0, WeaponWheelConfig.maxSlots - #gadgets)
    local out, seen = {}, {}
    local function add(w, label)
        local icon = w.group
        if w.group == "gadget" then
            icon = GADGET_ICONS[w.label] or "unknown"
        end
        out[#out + 1] = {
            id = tostring(#out + 1),
            hash = w.hash,
            label = label,
            group = WeaponWheelConfig.groupLabels[w.group] or tostring(w.group),
            icon = icon,
            held = w.held == true,
        }
    end
    for i = 1, math.min(#weapons, maxWeapons) do
        local w = weapons[i]
        local label = WeaponWheelConfig.groupLabels[w.group] or tostring(w.group)
        if (perGroup[w.group] or 0) > 1 then
            seen[w.group] = (seen[w.group] or 0) + 1
            label = label .. " " .. seen[w.group]
        end
        add(w, label)
    end
    for _, g in ipairs(gadgets) do
        if #out >= WeaponWheelConfig.maxSlots then
            break
        end
        add(g, (type(g.label) == "string" and g.label ~= "") and g.label or "Gadget")
    end
    return out
end

local function closeWheel(reason)
    local seq = pendingOpen and pendingOpen.seq or openSeq
    if wheelOpen or pendingOpen ~= nil or focusOwned then
        closedAt = nowMs()
    end
    wheelOpen = false
    pendingOpen = nil
    renderedSeq = 0
    recordTrace(reason or "close", seq)
    if type(SendNUIMessage) == "function" then
        pcall(SendNUIMessage, {
            action = "close",
            seq = seq,
            entries = {},
            emptyHands = true,
        })
    end
    releaseFocus(reason or "close")
    return false
end

local function dispatchOpen(req)
    req.sent = true
    recordTrace("open_sent", req.seq)
    if type(SendNUIMessage) == "function" then
        pcall(SendNUIMessage, {
            action = "open",
            seq = req.seq,
            entries = req.entries,
            emptyHands = req.emptyHands,
        })
    end
end

local function checkPendingTimeout(nowOverride)
    if pendingOpen == nil then
        return false
    end
    if renderedSeq == pendingOpen.seq then
        return false
    end
    local now = type(nowOverride) == "number" and nowOverride or nowMs()
    if now - pendingOpen.requestedAt >= RENDER_ACK_TIMEOUT_MS then
        closeWheel("timeout_close")
        return true
    end
    return false
end

local function setWheel(open)
    if open ~= true then
        return closeWheel("close")
    end
    if otherNuiOwnsFocus() then
        recordTrace("blocked_other_nui", openSeq)
        return false
    end
    openSeq = openSeq + 1
    entries = buildEntries()
    local held = 0
    if type(GetSelectedWeapon) == "function" then
        local ok, h = pcall(GetSelectedWeapon)
        held = ok and h or 0
    end
    local req = {
        seq = openSeq,
        entries = entries,
        emptyHands = held == 0,
        requestedAt = nowMs(),
        sent = false,
    }
    wheelOpen = true
    pendingOpen = req
    renderedSeq = 0
    recordTrace("input_open", req.seq)
    if uiReady then
        dispatchOpen(req)
    else
        recordTrace("open_buffered", req.seq)
    end
    if type(SetTimeout) == "function" then
        local expectedSeq = req.seq
        pcall(SetTimeout, RENDER_ACK_TIMEOUT_MS, function()
            if pendingOpen ~= nil and pendingOpen.seq == expectedSeq then
                checkPendingTimeout()
            end
        end)
    end
    return true
end

local function selectById(id)
    if id == "holster" then
        return type(SelectWeapon) == "function" and pcall(SelectWeapon, 0) and true or false
    end
    for _, e in ipairs(entries) do
        if e.id == id then
            if type(SelectWeapon) ~= "function" then
                return false
            end
            local ok, drawn = pcall(SelectWeapon, e.hash)
            return ok and drawn == true
        end
    end
    return false
end

-- Tab and /weaponwheel open this wheel only when the server hides the game's own wheel with
-- `disable_native_weapon_wheel = true` under [story]. Otherwise Tab stays with the game's wheel.
local function keyWheelEnabled()
    return type(GetStorySwitch) == "function" and GetStorySwitch("disable_native_weapon_wheel") == true
end

RegisterCommand("weaponwheel", function()
    if not keyWheelEnabled() and not wheelOpen then
        return
    end
    setWheel(not wheelOpen)
end)

-- Press opens (or closes an open wheel). A release before ready/first-paint cancels the pending
-- open immediately so no invisible wheel or stuck cursor can appear later.
RegisterCommand("+weaponwheel", function()
    if not wheelOpen and keyWheelEnabled() and nowMs() - closedAt >= REOPEN_GUARD_MS then
        setWheel(true)
    end
end)
RegisterCommand("-weaponwheel", function()
    recordTrace("input_release", openSeq)
    if not wheelOpen then
        return
    end
    if pendingOpen ~= nil and renderedSeq ~= pendingOpen.seq then
        closeWheel("release_before_ready")
        return
    end
    if type(SendNUIMessage) == "function" then
        pcall(SendNUIMessage, { action = "release", seq = renderedSeq })
    end
end)
RegisterKeyMapping("+weaponwheel", "Weapon wheel", "keyboard", WeaponWheelConfig.key)

local function acceptPick(id, seq)
    if not wheelOpen then
        recordTrace("stale_pick", tonumber(seq) or 0, "wheel_closed")
        return false
    end
    if seq ~= nil and tonumber(seq) ~= openSeq then
        recordTrace("stale_pick", tonumber(seq) or 0, "seq_mismatch")
        return false
    end
    local ok = selectById(id)
    closeWheel("pick")
    return ok
end

if type(RegisterNUICallback) == "function" then
    RegisterNUICallback("ready", function(_data, cb)
        uiReady = true
        recordTrace("mount_ready", openSeq)
        if pendingOpen ~= nil and not pendingOpen.sent then
            if not checkPendingTimeout() then
                dispatchOpen(pendingOpen)
            end
        end
        if type(cb) == "function" then
            cb({ ok = true })
        end
    end)
    RegisterNUICallback("rendered", function(data, cb)
        local seq = type(data) == "table" and tonumber(data.seq) or 0
        if wheelOpen and pendingOpen ~= nil and pendingOpen.seq == seq then
            if otherNuiOwnsFocus() then
                closeWheel("blocked_other_nui")
                if type(cb) == "function" then
                    cb({ ok = false, reason = "blocked_other_nui" })
                end
                return
            end
            renderedSeq = seq
            pendingOpen = nil
            recordTrace("first_paint", seq)
            if type(SetNuiFocus) == "function" then
                local okFocus, focused = pcall(SetNuiFocus, true, true)
                if not okFocus or focused == false then
                    closeWheel("focus_refused")
                    if type(cb) == "function" then
                        cb({ ok = false, reason = "focus_refused" })
                    end
                    return
                end
            end
            focusOwned = true
            recordTrace("focus_set", seq)
            if type(cb) == "function" then
                cb({ ok = true })
            end
        else
            if type(SendNUIMessage) == "function" then
                pcall(SendNUIMessage, { action = "close", seq = seq })
            end
            if type(cb) == "function" then
                cb({ ok = false, reason = "stale_seq" })
            end
        end
    end)
    RegisterNUICallback("pick", function(data, cb)
        local id = type(data) == "table" and data.id or nil
        local seq = type(data) == "table" and data.seq or nil
        local ok = acceptPick(id, seq)
        if type(cb) == "function" then
            cb({ ok = ok })
        end
    end)
    RegisterNUICallback("close", function(data, cb)
        local seq = type(data) == "table" and tonumber(data.seq) or nil
        if seq ~= nil and seq ~= openSeq then
            if type(cb) == "function" then
                cb({ ok = false, reason = "stale_seq" })
            end
            return
        end
        closeWheel("ui_close")
        if type(cb) == "function" then
            cb({ ok = true })
        end
    end)
end

if type(RegisterNetEvent) == "function" then
    RegisterNetEvent("cta:death:downed", function()
        if wheelOpen or pendingOpen ~= nil or focusOwned then
            closeWheel("player_downed")
        end
    end)
end

if type(AddStateBagChangeHandler) == "function" then
    AddStateBagChangeHandler("player:downed", nil, function(bag, _key, val)
        if val ~= true then
            return
        end
        local me = type(GetLocalPlayerServerId) == "function" and GetLocalPlayerServerId() or nil
        if me and bag == "player:" .. tostring(me) and (wheelOpen or pendingOpen ~= nil or focusOwned) then
            closeWheel("player_downed")
        end
    end)
end

if type(AddEventHandler) == "function" then
    AddEventHandler("onResourceStop", function(resName)
        if resName == "americasm-weaponwheel" then
            closeWheel("resource_stop")
        end
    end)
end

exports("IsKeyWheelEnabled", function()
    return keyWheelEnabled()
end)
exports("OpenWheel", function()
    return setWheel(true)
end)

exports("CloseWheel", function()
    closeWheel("close")
    return true
end)

exports("GetEntries", function()
    return buildEntries()
end)

exports("SelectById", function(id)
    if #entries == 0 then
        entries = buildEntries()
    end
    return selectById(id)
end)

exports("IsWheelOpen", function()
    return wheelOpen
end)

exports("IsWheelFocused", function()
    return focusOwned
end)

exports("IsWheelRendered", function()
    return wheelOpen and renderedSeq > 0 and pendingOpen == nil
end)

exports("TickTimeout", function(nowOverride)
    return checkPendingTimeout(nowOverride)
end)

exports("GetTrace", function()
    return trace
end)

exports("AcceptPickForSeq", function(id, seq)
    return acceptPick(id, seq)
end)
