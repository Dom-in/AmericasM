-- Emote wheel: F5 (rebindable) or /emotes toggles a radial menu; a click plays the emote through
-- PlayEmote, which syncs it to nearby players. Esc or a click outside closes it.
-- Active emotes automatically cancel on movement, vehicle entry, combat/damage/ragdoll, or stop.

local wheelOpen = false
local focusOwned = false
local activeEmoteId = nil
local activeStartPos = nil
local activeStartHealth = nil
local watcherRunning = false
local MOVE_CANCEL_DIST_SQ = 0.35 * 0.35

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
        if type(owner) == "string" and owner ~= "" and owner ~= "americasm-emotes" then
            return true
        end
    end
    return false
end

local function setWheel(open, forceFocusRelease)
    local wantOpen = open == true
    if wantOpen and otherNuiOwnsFocus() then
        return false
    end
    wheelOpen = wantOpen
    if type(SendNUIMessage) == "function" then
        local entries = {}
        if wheelOpen then
            for i = 1, #EmotesConfig.emotes do
                local e = EmotesConfig.emotes[i]
                entries[i] = { id = e.id, label = e.label }
            end
        end
        pcall(SendNUIMessage, { action = wheelOpen and "open" or "close", emotes = entries })
    end
    if type(SetNuiFocus) == "function" then
        if wheelOpen then
            local okF, focused = pcall(SetNuiFocus, true, true)
            if not okF or focused == false then
                wheelOpen = false
                focusOwned = false
                return false
            end
            focusOwned = true
        elseif focusOwned or forceFocusRelease == true then
            focusOwned = false
            pcall(SetNuiFocus, false, false)
        end
    else
        focusOwned = wheelOpen
    end
    return wheelOpen
end

local function isInVehicle()
    if type(IsPlayerInVehicle) == "function" then
        local ok, inside = pcall(IsPlayerInVehicle)
        if ok and inside == true then
            return true
        end
    end
    return false
end

local function isPlayerDowned()
    if type(GetStateBag) == "function" and type(GetLocalPlayerServerId) == "function" then
        local okId, me = pcall(GetLocalPlayerServerId)
        if okId and me then
            local okBag, downed = pcall(GetStateBag, "player:" .. tostring(me), "player:downed")
            if okBag and downed == true then
                return true
            end
        end
    end
    return false
end

local function isRagdollOrCombat()
    if type(GetSelectedWeapon) == "function" then
        local okW, wep = pcall(GetSelectedWeapon)
        if okW and type(wep) == "number" and wep ~= 0 then
            return true
        end
    end
    if type(IsPedRagdoll) == "function" then
        local ok, v = pcall(IsPedRagdoll, -1)
        if ok and v == true then return true end
    end
    if type(IsPedInMeleeCombat) == "function" then
        local ok, v = pcall(IsPedInMeleeCombat, -1)
        if ok and v == true then return true end
    end
    if type(IsPedShooting) == "function" then
        local ok, v = pcall(IsPedShooting, -1)
        if ok and v == true then return true end
    end
    if type(IsPedFalling) == "function" then
        local ok, v = pcall(IsPedFalling, -1)
        if ok and v == true then return true end
    end
    return false
end

local function stopActiveEmote()
    local wasActive = activeEmoteId ~= nil
    activeEmoteId = nil
    activeStartPos = nil
    activeStartHealth = nil
    if type(StopEmote) == "function" then
        pcall(StopEmote)
    end
    return wasActive
end

local function shouldCancelActiveEmote()
    if activeEmoteId == nil then
        return false
    end
    if isInVehicle() or isPlayerDowned() or isRagdollOrCombat() then
        return true
    end
    if type(GetPlayerHealth) == "function" then
        local okH, hp = pcall(GetPlayerHealth)
        if okH and type(hp) == "number" then
            if hp <= 0 or (activeStartHealth ~= nil and hp < activeStartHealth) then
                return true
            end
        end
    end
    if activeStartPos ~= nil and type(GetPlayerCoords) == "function" then
        local okC, x, y, z = pcall(GetPlayerCoords)
        if okC and type(x) == "number" and type(y) == "number" and type(z) == "number" then
            local dx = x - activeStartPos.x
            local dy = y - activeStartPos.y
            local dz = z - activeStartPos.z
            if (dx * dx + dy * dy + dz * dz) > MOVE_CANCEL_DIST_SQ then
                return true
            end
        end
    end
    return false
end

local function ensureEmoteWatcher()
    if watcherRunning or type(CreateThread) ~= "function" or type(Wait) ~= "function" then
        return
    end
    watcherRunning = true
    CreateThread(function()
        while activeEmoteId ~= nil do
            Wait(100)
            if activeEmoteId ~= nil and shouldCancelActiveEmote() then
                stopActiveEmote()
            end
        end
        watcherRunning = false
    end)
end

local function playById(id)
    local e = FindEmote(id)
    if e == nil or type(PlayEmote) ~= "function" then
        return false
    end
    if isInVehicle() or isPlayerDowned() then
        return false
    end
    local ok = pcall(PlayEmote, e.dict, e.clip, e.flags or 1)
    if not ok then
        return false
    end
    activeEmoteId = e.id
    activeStartPos = nil
    activeStartHealth = nil
    if type(GetPlayerCoords) == "function" then
        local okC, x, y, z = pcall(GetPlayerCoords)
        if okC and type(x) == "number" and type(y) == "number" and type(z) == "number" then
            activeStartPos = { x = x, y = y, z = z }
        end
    end
    if type(GetPlayerHealth) == "function" then
        local okH, hp = pcall(GetPlayerHealth)
        if okH and type(hp) == "number" then
            activeStartHealth = hp
        end
    end
    ensureEmoteWatcher()
    return true
end

RegisterCommand("emotes", function()
    setWheel(not wheelOpen)
end)

-- Press opens or closes; release does nothing (a toggle, so the mouse is free to pick).
RegisterCommand("+emotewheel", function()
    setWheel(not wheelOpen)
end)
RegisterCommand("-emotewheel", function() end)
RegisterKeyMapping("+emotewheel", "Open emote wheel", "keyboard", EmotesConfig.key)

if type(RegisterNUICallback) == "function" then
    RegisterNUICallback("emote", function(data, cb)
        local id = type(data) == "table" and data.id or nil
        local ok = playById(id)
        setWheel(false)
        if type(cb) == "function" then
            cb({ ok = ok })
        end
    end)
    RegisterNUICallback("stop", function(_data, cb)
        stopActiveEmote()
        setWheel(false)
        if type(cb) == "function" then
            cb({ ok = true })
        end
    end)
    RegisterNUICallback("close", function(_data, cb)
        setWheel(false)
        if type(cb) == "function" then
            cb({ ok = true })
        end
    end)
end

local function onCancelEvent()
    if activeEmoteId ~= nil then
        stopActiveEmote()
    end
end

if type(AddEventHandler) == "function" then
    AddEventHandler("americasm:player:ragdoll", onCancelEvent)
    AddEventHandler("americasm:player:combat", onCancelEvent)
    AddEventHandler("americasm:player:enteredVehicle", onCancelEvent)
    AddEventHandler("americasm:emote:cancel", onCancelEvent)
    AddEventHandler("onResourceStop", function(resName)
        if resName == "americasm-emotes" then
            setWheel(false, true)
            if activeEmoteId ~= nil then
                stopActiveEmote()
            end
        end
    end)
end

if type(RegisterNetEvent) == "function" then
    RegisterNetEvent("cta:death:downed", function()
        if wheelOpen or focusOwned then
            setWheel(false)
        end
        onCancelEvent()
    end)
end

if type(AddStateBagChangeHandler) == "function" then
    AddStateBagChangeHandler("player:downed", nil, function(bag, _key, val)
        if val ~= true then
            return
        end
        local me = type(GetLocalPlayerServerId) == "function" and GetLocalPlayerServerId() or nil
        if me and bag == "player:" .. tostring(me) then
            if wheelOpen or focusOwned then
                setWheel(false)
            end
            onCancelEvent()
        end
    end)
end

exports("OpenWheel", function()
    return setWheel(true)
end)

exports("CloseWheel", function()
    setWheel(false)
    return true
end)

exports("IsWheelOpen", function()
    return wheelOpen
end)

exports("GetEmotes", function()
    return EmotesConfig.emotes
end)

exports("PlayEmoteById", function(id)
    return playById(id)
end)

exports("IsEmotePlaying", function()
    return activeEmoteId ~= nil
end)

exports("StopActiveEmote", function()
    return stopActiveEmote()
end)
