-- Client-side developer toolkit: async TriggerCallback, [E] interaction zones, and toast/help wrappers.

local nextReqId = 1
local clockMs = 0
local MAX_PENDING_CALLBACKS = 256
local MAX_COMPLETED_RESULTS = 256
local DEFAULT_CALLBACK_TIMEOUT_MS = 10000

local pendingCallbacks = {}
local pendingOrder = {}
local pendingHead = 1
local pendingTail = 0
local pendingCount = 0

local completedResults = {}
local completedOrder = {}
local completedHead = 1
local completedTail = 0
local completedCount = 0

local interactZones = {}

local function getCallbackTimeoutMs()
    local configured = CtaLibConfig and tonumber(CtaLibConfig.callbackTimeoutMs) or DEFAULT_CALLBACK_TIMEOUT_MS
    if configured < 100 then
        return 100
    end
    return math.floor(configured)
end

local function getResultTtlMs()
    local configured = CtaLibConfig and tonumber(CtaLibConfig.callbackResultTtlMs) or getCallbackTimeoutMs()
    if configured < 100 then
        return 100
    end
    return math.floor(configured)
end

local function compactPendingQueue()
    if pendingCount <= 0 then
        pendingOrder = {}
        pendingHead = 1
        pendingTail = 0
        pendingCount = 0
    end
end

local function compactCompletedQueue()
    if completedCount <= 0 then
        completedOrder = {}
        completedHead = 1
        completedTail = 0
        completedCount = 0
    end
end

local function evictOldestPending()
    while pendingHead <= pendingTail do
        local oldId = pendingOrder[pendingHead]
        pendingOrder[pendingHead] = nil
        pendingHead = pendingHead + 1
        if oldId ~= nil and pendingCallbacks[oldId] ~= nil then
            pendingCallbacks[oldId] = nil
            pendingCount = pendingCount - 1
            break
        end
    end
    compactPendingQueue()
end

local function evictOldestCompleted()
    while completedHead <= completedTail do
        local oldId = completedOrder[completedHead]
        completedOrder[completedHead] = nil
        completedHead = completedHead + 1
        if oldId ~= nil and completedResults[oldId] ~= nil then
            completedResults[oldId] = nil
            completedCount = completedCount - 1
            break
        end
    end
    compactCompletedQueue()
end

local function pruneCallbacks(now)
    while pendingHead <= pendingTail do
        local id = pendingOrder[pendingHead]
        local entry = id ~= nil and pendingCallbacks[id] or nil
        if entry == nil then
            pendingOrder[pendingHead] = nil
            pendingHead = pendingHead + 1
        elseif now >= entry.expiresAtMs then
            pendingOrder[pendingHead] = nil
            pendingHead = pendingHead + 1
            pendingCallbacks[id] = nil
            pendingCount = pendingCount - 1
        else
            break
        end
    end
    compactPendingQueue()

    while completedHead <= completedTail do
        local id = completedOrder[completedHead]
        local entry = id ~= nil and completedResults[id] or nil
        if entry == nil then
            completedOrder[completedHead] = nil
            completedHead = completedHead + 1
        elseif now >= entry.expiresAtMs then
            completedOrder[completedHead] = nil
            completedHead = completedHead + 1
            completedResults[id] = nil
            completedCount = completedCount - 1
        else
            break
        end
    end
    compactCompletedQueue()
end

local function clearCallbacks()
    pendingCallbacks = {}
    pendingOrder = {}
    pendingHead = 1
    pendingTail = 0
    pendingCount = 0
    completedResults = {}
    completedOrder = {}
    completedHead = 1
    completedTail = 0
    completedCount = 0
end

if type(OnTick) == "function" then
    OnTick(function(dtMs)
        local delta = tonumber(dtMs) or 0
        if delta > 0 then
            clockMs = clockMs + delta
        end
        if pendingCount > 0 or completedCount > 0 then
            pruneCallbacks(clockMs)
        end
    end)
end

local function notifyClient(text)
    local msg = CtaLib.Trim(tostring(text or ""))
    if msg == "" then
        return false
    end
    if ShowNotification then
        ShowNotification(msg)
    end
    print("[Notify] " .. msg)
    return true
end

local function showHelpClient(text)
    local msg = CtaLib.Trim(tostring(text or ""))
    if msg == "" then
        return false
    end
    if ShowHelpText then
        ShowHelpText(msg)
    end
    return true
end

local function triggerCallback(name, ...)
    local key = CtaLib.Trim(name)
    if key == "" then
        return 0
    end
    pruneCallbacks(clockMs)
    while pendingCount >= MAX_PENDING_CALLBACKS do
        evictOldestPending()
    end
    local reqId = nextReqId
    nextReqId = nextReqId + 1
    local args = { ... }
    pendingCallbacks[reqId] = {
        name = key,
        createdAtMs = clockMs,
        expiresAtMs = clockMs + getCallbackTimeoutMs(),
    }
    pendingTail = pendingTail + 1
    pendingOrder[pendingTail] = reqId
    pendingCount = pendingCount + 1
    TriggerServerEvent("cta:lib:callbackRequest", reqId, key, args)
    return reqId
end

local function registerInteractZone(id, x, y, z, radius, prompt, eventName)
    local key = CtaLib.Trim(id)
    if key == "" then
        return false
    end
    interactZones[key] = {
        id = key,
        x = tonumber(x) or 0.0,
        y = tonumber(y) or 0.0,
        z = tonumber(z) or 0.0,
        radius = CtaLib.Clamp(radius or CtaLibConfig.defaultInteractRadius, 0.5, 50.0),
        prompt = CtaLib.Trim(prompt or "[E] Interact"),
        eventName = CtaLib.Trim(eventName or ""),
    }
    return true
end

local function findNearestZone(px, py, pz)
    local best = nil
    local bestDist = 1e9
    for _, zone in pairs(interactZones) do
        local d = CtaLib.Distance3D(px, py, pz, zone.x, zone.y, zone.z)
        if d <= zone.radius and d < bestDist then
            best = zone
            bestDist = d
        end
    end
    return best
end

RegisterKeyMapping("+cta_lib_interact", "Interact With Nearby Point", "keyboard", CtaLibConfig.defaultInteractKey)

RegisterCommand("+cta_lib_interact", function(src, args)
    if not GetPlayerCoords then
        return
    end
    local px, py, pz = GetPlayerCoords(src or 0)
    if px == nil then
        return
    end
    local zone = findNearestZone(px, py, pz)
    if zone ~= nil then
        showHelpClient(zone.prompt)
        if zone.eventName ~= "" then
            TriggerEvent(zone.eventName, zone.id)
        end
    end
end, false)

RegisterNetEvent("cta:lib:callbackResponse", function(reqId, ok, result)
    pruneCallbacks(clockMs)
    local id = tonumber(reqId)
    if id == nil or id <= 0 or pendingCallbacks[id] == nil then
        return
    end
    pendingCallbacks[id] = nil
    pendingCount = pendingCount - 1
    compactPendingQueue()
    while completedCount >= MAX_COMPLETED_RESULTS do
        evictOldestCompleted()
    end
    completedResults[id] = {
        ok = (ok == true),
        result = result,
        completedAtMs = clockMs,
        expiresAtMs = clockMs + getResultTtlMs(),
    }
    completedTail = completedTail + 1
    completedOrder[completedTail] = id
    completedCount = completedCount + 1
end)

RegisterNetEvent("cta:lib:notify", function(text)
    notifyClient(text)
    if type(SendNUIMessage) == "function" then
        pcall(SendNUIMessage, {
            action = "notify",
            data = { description = tostring(text or ""), type = "info", duration = 4000 },
        })
    end
end)

-- Shared Flat Industrial NUI bridge for all resources importing `@americasm-lib/init.lua`
AddEventHandler("americasm:lib:nui:send", function(action, data)
    if type(SendNUIMessage) == "function" then
        pcall(SendNUIMessage, {
            action = tostring(action or ""),
            data = type(data) == "table" and data or {},
        })
    end
end)

AddEventHandler("americasm:lib:nui:focus", function(hasFocus, hasCursor, keepInput)
    if type(SetNuiFocus) == "function" then
        pcall(SetNuiFocus, hasFocus == true, hasCursor == true)
    end
    if type(SetNuiFocusKeepInput) == "function" then
        pcall(SetNuiFocusKeepInput, keepInput == true)
    end
end)

if type(RegisterNUICallback) == "function" then
    local function releaseLibFocus()
        if type(SetNuiFocus) == "function" then
            pcall(SetNuiFocus, false, false)
        end
        if type(SetNuiFocusKeepInput) == "function" then
            pcall(SetNuiFocusKeepInput, false)
        end
    end

    RegisterNUICallback("lib:contextSelect", function(data, cb)
        releaseLibFocus()
        TriggerEvent("americasm:lib:nui:reply", "contextSelect", data or {})
        if type(cb) == "function" then cb({ ok = true }) end
    end)

    RegisterNUICallback("lib:contextBack", function(data, cb)
        TriggerEvent("americasm:lib:nui:reply", "contextBack", data or {})
        if type(cb) == "function" then cb({ ok = true }) end
    end)

    RegisterNUICallback("lib:contextClose", function(data, cb)
        releaseLibFocus()
        TriggerEvent("americasm:lib:nui:reply", "contextClose", data or {})
        if type(cb) == "function" then cb({ ok = true }) end
    end)

    RegisterNUICallback("lib:progressComplete", function(data, cb)
        TriggerEvent("americasm:lib:nui:reply", "progressComplete", data or {})
        if type(cb) == "function" then cb({ ok = true }) end
    end)

    RegisterNUICallback("lib:skillCheckResult", function(data, cb)
        releaseLibFocus()
        TriggerEvent("americasm:lib:nui:reply", "skillCheckResult", data or {})
        if type(cb) == "function" then cb({ ok = true }) end
    end)

    RegisterNUICallback("lib:inputSubmit", function(data, cb)
        releaseLibFocus()
        TriggerEvent("americasm:lib:nui:reply", "inputSubmit", data or {})
        if type(cb) == "function" then cb({ ok = true }) end
    end)

    RegisterNUICallback("lib:inputCancel", function(data, cb)
        releaseLibFocus()
        TriggerEvent("americasm:lib:nui:reply", "inputCancel", data or {})
        if type(cb) == "function" then cb({ ok = true }) end
    end)

    RegisterNUICallback("lib:targetSelect", function(data, cb)
        releaseLibFocus()
        TriggerEvent("americasm:lib:nui:reply", "targetSelect", data or {})
        if type(cb) == "function" then cb({ ok = true }) end
    end)

    RegisterNUICallback("lib:targetClose", function(data, cb)
        releaseLibFocus()
        TriggerEvent("americasm:lib:nui:reply", "targetClose", data or {})
        if type(cb) == "function" then cb({ ok = true }) end
    end)
end

exports("TriggerCallback", function(name, ...)
    return triggerCallback(name, ...)
end)

exports("GetCallbackResult", function(reqId)
    pruneCallbacks(clockMs)
    local id = tonumber(reqId)
    if id == nil or id <= 0 then
        return nil
    end
    local entry = completedResults[id]
    if entry == nil then
        return nil
    end
    completedResults[id] = nil
    completedCount = completedCount - 1
    compactCompletedQueue()
    return {
        ok = entry.ok,
        result = entry.result,
    }
end)

exports("GetCallbackStats", function()
    pruneCallbacks(clockMs)
    return {
        pending = pendingCount,
        completed = completedCount,
    }
end)

exports("RegisterInteractZone", function(id, x, y, z, radius, prompt, eventName)
    return registerInteractZone(id, x, y, z, radius, prompt, eventName)
end)

exports("RemoveInteractZone", function(id)
    local key = CtaLib.Trim(id)
    if interactZones[key] ~= nil then
        interactZones[key] = nil
        return true
    end
    return false
end)

exports("FindNearestZone", function(px, py, pz)
    return findNearestZone(px, py, pz)
end)

exports("Notify", function(text)
    return notifyClient(text)
end)

exports("HelpText", function(text)
    return showHelpClient(text)
end)

AddEventHandler("onResourceStart", function(resName)
    if resName == "americasm-lib" then
        print("americasm-lib client toolkit ready")
    end
end)

AddEventHandler("onResourceStop", function(resName)
    if resName == "americasm-lib" then
        clearCallbacks()
        interactZones = {}
    end
end)
