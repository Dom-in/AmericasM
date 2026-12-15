-- Taxi meter client: HUD display for driver and seated passengers, F5 focus toggle,
-- /taximeter (/meter) driver commands, and vehicle seat tracking. All fare math and
-- permissions are enforced on the server.

local M = ASXJobsConfig.taxiMeter or {}
local focused = false
local currentMeter = nil
local lastNetId, lastSeat = 0, -1

local function nui(action, data)
    SendNUIMessage({ action = action, data = data })
end

local function setFocus(on)
    if focused == on then
        return
    end
    focused = on
    SetNuiFocus(on, on)
end

local function hideAll()
    currentMeter = nil
    setFocus(false)
    nui("hide")
end

local function currentVehicleInfo()
    if type(GetPlayerVehicle) ~= "function" then
        return 0, -1, nil
    end
    local netId, seat = GetPlayerVehicle()
    netId = math.tointeger(tonumber(netId)) or 0
    seat = math.tointeger(tonumber(seat)) or -1
    local driverHint = nil
    if netId > 0 and seat >= 1 and type(GetVehicleState) == "function" then
        local st = GetVehicleState(netId)
        if type(st) == "table" and type(st.occupants) == "table" then
            driverHint = math.tointeger(tonumber(st.occupants[0]))
        end
    end
    return netId, seat, driverHint
end

local function openDriverControls()
    if not ASX.IsPlayerLoaded() then
        return
    end
    CreateThread(function()
        local res = lib.callback.await("asx:jobs:taxi:meter:state")
        if type(res) ~= "table" or not res.ok then
            lib.notify({ title = "Taxi Meter", description = type(res) == "table" and res.error or "Try again in a moment", type = "error" })
            return
        end
        local isDriver = res.canDrive or (type(res.meter) == "table" and res.meter.isDriver == true)
        if not isDriver then
            lib.notify({ title = "Taxi Meter", description = "Go on duty as a taxi driver to control the meter.", type = "error" })
            return
        end
        currentMeter = res.meter
        setFocus(true)
        nui("focus", { focused = true, canDrive = true, meter = res.meter, rates = res.rates })
    end)
end

local function closeDriverControls()
    setFocus(false)
    nui("focus", { focused = false, meter = currentMeter })
end

local function toggleDriverControls()
    if focused then
        closeDriverControls()
    else
        openDriverControls()
    end
end

local function runAction(action, fromUi)
    CreateThread(function()
        local res
        if action == "start" then
            local netId, seat = currentVehicleInfo()
            res = lib.callback.await("asx:jobs:taxi:meter:start", (netId > 0 and seat == 0) and netId or nil)
        else
            res = lib.callback.await("asx:jobs:taxi:meter:" .. action)
        end
        if type(res) ~= "table" then
            res = { ok = false, error = "no answer" }
        end
        if res.ok then
            if action == "stop" then
                currentMeter = nil
                setFocus(false)
                nui("hide")
                if not fromUi then
                    local msg = res.billed
                        and ("Trip complete: $%d billed to passenger."):format(res.fare or 0)
                        or ("Trip complete: $%d."):format(res.fare or 0)
                    lib.notify({ title = "Taxi Meter", description = msg, type = "success" })
                end
            else
                currentMeter = res.meter
                if fromUi then
                    nui("result", { ok = true, meter = res.meter })
                else
                    nui("sync", { meter = res.meter, focused = focused })
                end
            end
        else
            if fromUi then
                nui("result", { ok = false, error = res.error or "action failed" })
            else
                lib.notify({ title = "Taxi Meter", description = res.error or "Action failed", type = "error" })
            end
        end
    end)
end

-- Keybind & commands ----------------------------------------------------------------------------

lib.addKeybind({
    name = "asx_taximeter",
    description = "Taxi meter controls",
    defaultKey = M.key or "F5",
    onPressed = toggleDriverControls,
})

local VALID_ACTIONS = { start = true, pause = true, resume = true, reset = true, stop = true }

local function handleCommand(_, args)
    local sub = type(args) == "table" and args[1] and tostring(args[1]):lower() or nil
    if sub == nil or sub == "" then
        toggleDriverControls()
        return
    end
    if VALID_ACTIONS[sub] then
        runAction(sub, false)
        return
    end
    lib.notify({ title = "Taxi Meter", description = "Use /taximeter [start|pause|resume|reset|stop]", type = "inform" })
end

RegisterCommand(M.command or "taximeter", handleCommand, false)
RegisterCommand("meter", handleCommand, false)

-- NUI callbacks ---------------------------------------------------------------------------------

RegisterNUICallback("start", function(_, cb) runAction("start", true); cb({}) end)
RegisterNUICallback("pause", function(_, cb) runAction("pause", true); cb({}) end)
RegisterNUICallback("resume", function(_, cb) runAction("resume", true); cb({}) end)
RegisterNUICallback("reset", function(_, cb) runAction("reset", true); cb({}) end)
RegisterNUICallback("stop", function(_, cb) runAction("stop", true); cb({}) end)
RegisterNUICallback("close", function(_, cb) closeDriverControls(); cb({}) end)

-- Server sync events ----------------------------------------------------------------------------

RegisterNetEvent("asx:jobs:taxi:meter:sync", function(snap)
    if type(snap) ~= "table" then
        return
    end
    currentMeter = snap
    nui("sync", { meter = snap, focused = focused })
end)

RegisterNetEvent("asx:jobs:taxi:meter:stopped", function(summary)
    local wasDriver = currentMeter ~= nil and currentMeter.isDriver == true
    hideAll()
    if type(summary) == "table" then
        local fare = tonumber(summary.fare) or 0
        local desc
        if summary.billed then
            desc = wasDriver
                and ("Meter stopped: $%d bill sent to passenger."):format(fare)
                or ("Ride complete: $%d bill received (press F7 to pay)."):format(fare)
        elseif wasDriver and summary.billError then
            desc = ("Meter stopped ($%d). Bill not sent: %s"):format(fare, tostring(summary.billError))
        else
            desc = ("Meter stopped: $%d."):format(fare)
        end
        lib.notify({ title = "Taxi Meter", description = desc, type = "inform" })
    end
end)

RegisterNetEvent("asx:jobs:taxi:meter:hide", function()
    hideAll()
end)

-- Vehicle seat watcher (syncs passengers in the same vehicle) -----------------------------------

CreateThread(function()
    while true do
        Wait(500)
        if ASX.IsPlayerLoaded() then
            local netId, seat, driverHint = currentVehicleInfo()
            if netId ~= lastNetId or seat ~= lastSeat then
                lastNetId, lastSeat = netId, seat
                if netId == 0 and currentMeter and not currentMeter.isDriver then
                    hideAll()
                end
                local res = lib.callback.await("asx:jobs:taxi:meter:seat", netId, seat, driverHint)
                if type(res) == "table" and res.ok and type(res.meter) == "table" then
                    currentMeter = res.meter
                    nui("sync", { meter = res.meter, focused = focused })
                end
            end
        elseif lastNetId ~= 0 or lastSeat ~= -1 then
            lastNetId, lastSeat = 0, -1
        end
    end
end)

-- Cleanup ---------------------------------------------------------------------------------------

RegisterNetEvent("asx:playerLogout", function()
    lastNetId, lastSeat = 0, -1
    hideAll()
end)

AddEventHandler("onResourceStop", function(name)
    if name == GetCurrentResourceName() then
        hideAll()
    end
end)

AddEventHandler("asx:dev:screen", function(what)
    if what == "taximeter" then
        openDriverControls()
    elseif what == "close" and focused then
        closeDriverControls()
    end
end)
