-- Client-side F03 Notification Center Lua 5.4 resource API & NUI bridge for americasm-core-ui.
-- Provides structured notifications (categories, priority, deduplication/grouping, expiration,
-- per-resource mute controls, unread counts) while strictly excluding private chat and voice.

local EXCLUDED_CHANNELS = {
    private_chat = true,
    ["private-chat"] = true,
    privatechat = true,
    ["chat:private"] = true,
    dm = true,
    direct_message = true,
    whisper = true,
    pm = true,
    voice = true,
    voice_ptt = true,
    voice_proximity = true,
    proximity_voice = true,
    radio_voice = true,
    voip = true,
}

local VALID_MODES = {
    enabled = true,
    silent = true,
    important_only = true,
    muted = true,
}

local unreadCount = 0
local resourceModes = {}

-- Core `keybinds.rs` owns the authoritative `notification_inbox` (F1) keybind;
-- do not register a duplicate `RegisterKeyMapping` here.

-- Sandbox-safe two-pass single-quantifier trim (satisfies AmericasM Lua 5.4 ReDoS guard).
local function trimWhitespace(v)
    if v == nil then
        return ""
    end
    local s = tostring(v)
    s = s:gsub("^%s+", "")
    s = s:gsub("%s+$", "")
    return s
end

local function normalizeLower(v)
    return string.lower(trimWhitespace(v))
end

local function isExcluded(channel, category)
    if channel and EXCLUDED_CHANNELS[normalizeLower(channel)] then
        return true
    end
    if category and EXCLUDED_CHANNELS[normalizeLower(category)] then
        return true
    end
    return false
end

local function sendCenterMessage(action, payload)
    if type(SendNUIMessage) == "function" then
        pcall(SendNUIMessage, {
            type = "notifications:" .. tostring(action),
            payload = payload or {},
        })
    end
    if type(TriggerEvent) == "function" then
        pcall(TriggerEvent, "americasm:notifications:internal", action, payload or {})
    end
end

local function pushNotification(opts)
    local payload = {}
    if type(opts) == "string" then
        local trimmed = trimWhitespace(opts)
        if trimmed == "" then
            return false, "empty_notification"
        end
        payload.resource = tostring((GetCurrentResourceName and GetCurrentResourceName()) or "core")
        payload.title = "Notice"
        payload.body = trimmed
        payload.category = "resource"
        payload.priority = "normal"
    elseif type(opts) == "table" then
        if isExcluded(opts.channel, opts.category or opts.type) then
            return false, "excluded_channel"
        end
        payload.resource = tostring(opts.resource or (GetCurrentResourceName and GetCurrentResourceName()) or "core")
        payload.title = tostring(opts.title or "")
        payload.body = tostring(opts.body or opts.description or opts.message or opts.text or "")
        payload.category = normalizeLower(opts.category or opts.type or "resource")
        if payload.category == "" then
            payload.category = "resource"
        end
        payload.priority = normalizeLower(opts.priority or "normal")
        payload.groupKey = opts.groupKey or opts.group_key
        payload.durationMs = tonumber(opts.durationMs or opts.duration_ms or opts.duration)
        payload.sensitive = opts.sensitive == true
        payload.scope = normalizeLower(opts.scope or "server")
    else
        return false, "invalid_payload"
    end

    if payload.title == "" and payload.body == "" then
        return false, "empty_notification"
    end

    local resKey = normalizeLower(payload.resource or "core")
    if resourceModes[resKey] == "muted" then
        return false, "muted_by_resource"
    end

    unreadCount = unreadCount + 1
    if type(TriggerEvent) == "function" or type(SendNUIMessage) == "function" then
        sendCenterMessage("push", payload)
    elseif type(ShowNotification) == "function" and resourceModes[resKey] ~= "silent" then
        -- Legacy fallback only when structured Notification Center routing is unavailable
        -- (prevents duplicate insertion once structured event routing is wired).
        if resourceModes[resKey] ~= "important_only" or payload.priority == "important" or payload.priority == "critical" then
            local line = payload.title ~= "" and (payload.title .. ": " .. payload.body) or payload.body
            ShowNotification(line)
        end
    end
    return true
end

local function setResourceMode(resourceName, mode)
    local resKey = normalizeLower(resourceName)
    local normMode = normalizeLower(mode)
    if resKey == "" or not VALID_MODES[normMode] then
        return false
    end
    resourceModes[resKey] = normMode
    sendCenterMessage("setResourceMode", { resource = resKey, mode = normMode })
    return true
end

local function getResourceMode(resourceName)
    local resKey = normalizeLower(resourceName)
    return resourceModes[resKey] or "enabled"
end

local function toggleInbox(explicitOpen)
    if type(explicitOpen) == "boolean" then
        sendCenterMessage(explicitOpen and "open" or "close", {})
    else
        sendCenterMessage("toggle", {})
    end
    return true
end

local function markAllRead()
    unreadCount = 0
    sendCenterMessage("markAllRead", {})
    return true
end

if type(RegisterCommand) == "function" then
    RegisterCommand("notifications", function()
        toggleInbox(nil)
    end, false)
end

if type(RegisterNetEvent) == "function" then
    RegisterNetEvent("americasm:notifications:push", function(opts)
        pushNotification(opts)
    end)
    RegisterNetEvent("americasm:notifications:clearServer", function()
        unreadCount = 0
        sendCenterMessage("clearServer", {})
    end)
end

if type(RegisterNUICallback) == "function" then
    RegisterNUICallback("notifications:markRead", function(data, cb)
        if unreadCount > 0 then
            unreadCount = unreadCount - 1
        end
        sendCenterMessage("markRead", { id = data and tonumber(data.id) or 0 })
        if type(cb) == "function" then
            cb({ ok = true, unread = unreadCount })
        end
    end)
    RegisterNUICallback("notifications:markAllRead", function(_data, cb)
        markAllRead()
        if type(cb) == "function" then
            cb({ ok = true, unread = 0 })
        end
    end)
    RegisterNUICallback("notifications:dismiss", function(data, cb)
        sendCenterMessage("dismiss", { id = data and tonumber(data.id) or 0 })
        if type(cb) == "function" then
            cb({ ok = true })
        end
    end)
    RegisterNUICallback("notifications:setResourceMode", function(data, cb)
        local ok = setResourceMode(data and data.resource, data and data.mode)
        if type(cb) == "function" then
            cb({ ok = ok })
        end
    end)
    RegisterNUICallback("notifications:close", function(_data, cb)
        if type(SetNuiFocus) == "function" then
            SetNuiFocus(false, false)
        end
        toggleInbox(false)
        if type(cb) == "function" then
            cb({ ok = true })
        end
    end)
end

if type(exports) == "function" or type(exports) == "table" then
    exports("Notify", pushNotification)
    exports("GetUnreadCount", function()
        return unreadCount
    end)
    exports("SetResourceMode", setResourceMode)
    exports("GetResourceMode", getResourceMode)
    exports("SetResourceMuted", function(resourceName, muted)
        return setResourceMode(resourceName, muted and "muted" or "enabled")
    end)
    exports("SetResourceDuration", function(resourceName, durationMs)
        local resKey = normalizeLower(resourceName)
        if resKey == "" then
            return false
        end
        sendCenterMessage("setResourceDuration", {
            resource = resKey,
            durationMs = durationMs and tonumber(durationMs) or nil,
        })
        return true
    end)
    exports("ToggleInbox", toggleInbox)
    exports("MarkAllRead", markAllRead)
end

-- ============================================================================
-- F07 Streamer Mode Lua 5.4 Resource API & Sensitive UI Registration Bridge
-- ============================================================================

local streamerModeActive = false
local sensitiveUiRegistry = {}

-- Core `keybinds.rs` owns the authoritative `streamer_mode` (PGDN) keybind;
-- do not register a duplicate `RegisterKeyMapping` here.

local function sendStreamerMessage(action, payload)
    if type(SendNUIMessage) == "function" then
        pcall(SendNUIMessage, {
            type = "streamer:" .. tostring(action),
            payload = payload or {},
        })
    end
    if type(TriggerEvent) == "function" then
        pcall(TriggerEvent, "americasm:streamer:internal", action, payload or {})
    end
end

local function setStreamerMode(enabled)
    local nextState = enabled == true
    if streamerModeActive ~= nextState then
        streamerModeActive = nextState
        sendStreamerMessage("stateChanged", { enabled = streamerModeActive })
        if type(TriggerEvent) == "function" then
            pcall(TriggerEvent, "americasm:streamer:changed", streamerModeActive)
        end
    end
    return streamerModeActive
end

local function registerSensitiveUi(elementId, kind, fallbackLabel)
    local resName = normalizeLower((GetCurrentResourceName and GetCurrentResourceName()) or "core")
    local id = normalizeLower(elementId)
    if id == "" then
        return false
    end
    local entry = {
        resource = resName,
        elementId = id,
        kind = normalizeLower(kind or "custom"),
        fallbackLabel = tostring(fallbackLabel or "[Hidden ID]"),
    }
    sensitiveUiRegistry[resName .. ":" .. id] = entry
    sendStreamerMessage("registerSensitiveUi", entry)
    return true
end

local function unregisterSensitiveUi(elementId)
    local resName = normalizeLower((GetCurrentResourceName and GetCurrentResourceName()) or "core")
    local id = normalizeLower(elementId)
    if id == "" then
        return false
    end
    sensitiveUiRegistry[resName .. ":" .. id] = nil
    sendStreamerMessage("unregisterSensitiveUi", { resource = resName, elementId = id })
    return true
end

if type(RegisterCommand) == "function" then
    RegisterCommand("streamermode", function()
        setStreamerMode(not streamerModeActive)
    end, false)
end

local function isTrustedStreamerCaller()
    local invoker = type(GetInvokingResource) == "function" and GetInvokingResource() or nil
    return invoker == nil or invoker == "americasm-core-ui"
end

if type(exports) == "function" or type(exports) == "table" then
    exports("IsStreamerModeActive", function()
        return streamerModeActive
    end)
    exports("SetStreamerMode", function(enabled)
        if not isTrustedStreamerCaller() then
            return streamerModeActive
        end
        return setStreamerMode(enabled)
    end)
    exports("ToggleStreamerMode", function()
        if not isTrustedStreamerCaller() then
            return streamerModeActive
        end
        return setStreamerMode(not streamerModeActive)
    end)
    exports("RegisterSensitiveUi", registerSensitiveUi)
    exports("UnregisterSensitiveUi", unregisterSensitiveUi)
end
