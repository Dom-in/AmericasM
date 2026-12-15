-- Client-side V2 Proximity & Radio Voice HUD controller (F11 range cycle + P radio menu + /radiomenu).

local confirmedRangeIdx = VoiceUiConfig.defaultRangeIndex
local pendingRangeIdx = nil
local rangeLocked = false
local deniedReason = nil
local activeRadioFreq = 0
local pttKeyDown = false
local transmitting = false
local activeCarStation = "off"
local lastRadioError = nil
local streamerMuted = false
local preStreamerCarStation = nil

local carWheelOpen = false
local carUiReady = false
local carFocusOwned = false
local carOpenSeq = 0
local carRenderedSeq = 0
local carPendingOpen = nil
local carClosedAt = -1000000
local CAR_REOPEN_GUARD_MS = 250
local CAR_RENDER_ACK_TIMEOUT_MS = 500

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

local function isInVehicle()
    if type(IsPlayerInVehicle) ~= "function" then
        return false
    end
    local ok, inside = pcall(IsPlayerInVehicle)
    return ok and inside == true
end

local function otherNuiOwnsFocus()
    if carFocusOwned then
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
        if type(owner) == "string" and owner ~= "" and owner ~= "americasm-voice-ui" then
            return true
        end
    end
    return false
end

local function releaseCarRadioFocus(reason)
    local hadFocus = carFocusOwned
    carFocusOwned = false
    if type(SetNuiFocus) == "function" and (hadFocus or reason == "resource_stop" or reason == "timeout_close") then
        pcall(SetNuiFocus, false, false)
    end
end

local function closeCarRadioWheel(reason)
    local seq = carPendingOpen and carPendingOpen.seq or carOpenSeq
    if carWheelOpen or carPendingOpen ~= nil or carFocusOwned then
        carClosedAt = nowMs()
    end
    carWheelOpen = false
    carPendingOpen = nil
    carRenderedSeq = 0
    if type(SendNUIMessage) == "function" then
        pcall(SendNUIMessage, {
            action = "carRadioClose",
            seq = seq,
        })
    end
    releaseCarRadioFocus(reason or "close")
    return false
end

local function dispatchCarRadioOpen(req)
    req.sent = true
    if type(SendNUIMessage) == "function" then
        pcall(SendNUIMessage, {
            action = "carRadioOpen",
            seq = req.seq,
            stations = req.stations,
            activeStation = req.activeStation,
            voiceFreq = req.voiceFreq,
        })
    end
end

local function checkCarRadioTimeout(nowOverride)
    if carPendingOpen == nil then
        return false
    end
    if carRenderedSeq == carPendingOpen.seq then
        return false
    end
    local now = type(nowOverride) == "number" and nowOverride or nowMs()
    if now - carPendingOpen.requestedAt >= CAR_RENDER_ACK_TIMEOUT_MS then
        closeCarRadioWheel("timeout_close")
        return true
    end
    return false
end

local function openCarRadioWheel()
    if not isInVehicle() then
        return false
    end
    if otherNuiOwnsFocus() then
        return false
    end
    carOpenSeq = carOpenSeq + 1
    local req = {
        seq = carOpenSeq,
        stations = VoiceUiConfig.vehicleStations or {},
        activeStation = activeCarStation,
        voiceFreq = activeRadioFreq,
        requestedAt = nowMs(),
        sent = false,
    }
    carWheelOpen = true
    carPendingOpen = req
    carRenderedSeq = 0
    if carUiReady then
        dispatchCarRadioOpen(req)
    end
    if type(SetTimeout) == "function" then
        local expectedSeq = req.seq
        pcall(SetTimeout, CAR_RENDER_ACK_TIMEOUT_MS, function()
            if carPendingOpen ~= nil and carPendingOpen.seq == expectedSeq then
                checkCarRadioTimeout()
            end
        end)
    end
    return true
end

local function notify(msg, kind)
    if type(lib) == "table" and type(lib.notify) == "function" then
        lib.notify({ title = "Voice", description = tostring(msg), type = kind or "info" })
    elseif ShowNotification then
        ShowNotification(tostring(msg))
    end
end

local function specAt(idx)
    return VoiceUiConfig.ranges[idx] or VoiceUiConfig.ranges[VoiceUiConfig.defaultRangeIndex]
end

local function effectiveRangeIdx()
    return pendingRangeIdx or confirmedRangeIdx
end

local function requestRangeIdx(nextIdx)
    if rangeLocked then
        deniedReason = deniedReason or "voice range is locked by server policy"
        notify("Voice Range Locked: " .. tostring(deniedReason), "error")
        return false
    end
    local spec = VoiceUiConfig.ranges[nextIdx]
    if spec == nil then
        return false
    end
    pendingRangeIdx = nextIdx
    deniedReason = nil
    TriggerServerEvent("cta:voice:setRange", spec.id)
    return true
end

local function requestRangeById(rangeId)
    local _, idx = FindVoiceRangeById(rangeId)
    if idx == nil then
        return false
    end
    return requestRangeIdx(idx)
end

local function openRadioInputDialog()
    if type(lib) == "table" and type(lib.inputDialog) == "function" then
        lib.inputDialog("Radio Frequency", {
            {
                type = "number",
                label = "Channel (0 = OFF, 1-" .. tostring(VoiceUiConfig.maxRadioFreq) .. ")",
                default = activeRadioFreq,
            },
        }, function(values)
            if type(values) == "table" and values[1] ~= nil then
                TriggerServerEvent("cta:voice:setRadio", tonumber(values[1]) or 0)
            end
        end)
        return true
    end
    return false
end

local function openRadioUi()
    local spec = specAt(effectiveRangeIdx())
    if type(lib) == "table" and type(lib.registerContext) == "function" and type(lib.showContext) == "function" then
        if type(lib.getOpenContextMenu) == "function" and lib.getOpenContextMenu() == "americasm_radio_menu" then
            lib.hideContext(false)
            return false
        end
        local statusTitle = activeRadioFreq > 0
            and ("Active Channel: CH " .. tostring(activeRadioFreq))
            or "Radio Status: OFF (3D Proximity)"
        local statusDesc = string.format(
            "Proximity: %s (%dm) · Press P or /radio",
            spec.label,
            spec.meters
        )
        local options = {
            {
                title = statusTitle,
                description = statusDesc,
                disabled = true,
            },
            {
                title = "Tune Frequency (1-" .. tostring(VoiceUiConfig.maxRadioFreq) .. ")...",
                description = "Enter any channel manually (0 turns radio OFF)",
                onSelect = function()
                    openRadioInputDialog()
                end,
            },
        }
        if activeRadioFreq > 0 then
            options[#options + 1] = {
                title = "Disconnect Radio (OFF)",
                description = "Return to 3D proximity voice only",
                onSelect = function()
                    TriggerServerEvent("cta:voice:setRadio", 0)
                end,
            }
        end
        local presets = {
            { freq = 21, title = "CH 21 — Public Harbor", desc = "Open public channel" },
            { freq = 50, title = "CH 50 — Convoy / Logistics", desc = "Open public channel" },
            { freq = 100, title = "CH 100 — General", desc = "Open public channel" },
            { freq = 1, title = "CH 1 — Police Dispatch", desc = "Restricted emergency channel (1-10)" },
            { freq = 11, title = "CH 11 — EMS / Fire", desc = "Restricted emergency channel (11-20)" },
        }
        for i = 1, #presets do
            local p = presets[i]
            options[#options + 1] = {
                title = p.title,
                description = p.desc,
                onSelect = function()
                    TriggerServerEvent("cta:voice:setRadio", p.freq)
                end,
            }
        end
        lib.registerContext({
            id = "americasm_radio_menu",
            title = "Handheld Radio",
            options = options,
        })
        lib.showContext("americasm_radio_menu")
        return true
    end
    if openRadioInputDialog() then
        return true
    end
    local fallback = activeRadioFreq > 0
        and ("Radio CH " .. tostring(activeRadioFreq) .. " · Use /radio <1-" .. tostring(VoiceUiConfig.maxRadioFreq) .. "|off>")
        or ("Radio OFF · Use /radio <1-" .. tostring(VoiceUiConfig.maxRadioFreq) .. "|off>")
    if type(ShowHelpText) == "function" then
        ShowHelpText(fallback)
    else
        notify(fallback, "info")
    end
    return false
end

RegisterKeyMapping("+americasm_voice_range", "Cycle Voice Proximity Range", "keyboard", "F11")
RegisterKeyMapping("+americasm_radio", "Open Handheld Radio", "keyboard", "P")

RegisterCommand("+americasm_voice_range", function(_src, _args)
    local nextIdx = (effectiveRangeIdx() % #VoiceUiConfig.ranges) + 1
    if requestRangeIdx(nextIdx) then
        local spec = specAt(nextIdx)
        notify("Voice Range: " .. spec.label .. " (" .. tostring(spec.meters) .. "m, pending)", "info")
    end
end, false)

RegisterCommand("+americasm_voice_ptt", function(_src, _args)
    pttKeyDown = true
end, false)

RegisterCommand("-americasm_voice_ptt", function(_src, _args)
    pttKeyDown = false
end, false)

RegisterCommand("+americasm_radio", function(_src, _args)
    if carWheelOpen then
        closeCarRadioWheel("switch_to_comms")
    end
    openRadioUi()
end, false)

RegisterCommand("-americasm_radio", function(_src, _args) end, false)

-- In a car, Q opens the game's own radio wheel; this resource binds no car radio key.
RegisterNetEvent("cta:voice:requestRange", function(rangeId)
    requestRangeById(rangeId)
end)

RegisterNetEvent("cta:voice:txState", function(active)
    transmitting = (active == true)
end)

local function isCoreUiStreamerActive()
    if type(exports) == "table" and exports["americasm-core-ui"] ~= nil then
        local ok, active = pcall(function()
            return exports["americasm-core-ui"]:IsStreamerModeActive()
        end)
        if ok and active == true then
            return true
        end
    end
    return false
end

local function selectCarStation(id)
    local station = FindVehicleStationById(id)
    if station == nil or station.action == "comms" then
        return false
    end
    if station.id ~= "off" and (streamerMuted or isCoreUiStreamerActive()) then
        streamerMuted = true
        preStreamerCarStation = station.id
        activeCarStation = "off"
        TriggerServerEvent("cta:voice:setCarStation", "off")
        notify("Car Radio muted by Streamer Mode.", "warn")
        return false
    end
    if station.id == "off" then
        preStreamerCarStation = nil
    end
    activeCarStation = station.id
    TriggerServerEvent("cta:voice:setCarStation", station.id)
    if station.id == "off" then
        notify("Car Radio: OFF", "info")
    else
        notify("Car Radio: " .. station.label .. " (" .. station.freq .. ")", "success")
    end
    return true
end

local function applyStreamerModeState(enabled)
    local nextMuted = enabled == true
    if streamerMuted == nextMuted then
        return
    end
    streamerMuted = nextMuted
    if streamerMuted then
        if activeCarStation ~= "off" then
            preStreamerCarStation = activeCarStation
            activeCarStation = "off"
            TriggerServerEvent("cta:voice:setCarStation", "off")
            notify("Car Radio muted (Streamer Mode ON)", "info")
        end
        if carWheelOpen then
            closeCarRadioWheel("streamer_mode")
        end
    else
        if preStreamerCarStation ~= nil and preStreamerCarStation ~= "off" and isInVehicle() then
            local restoreId = preStreamerCarStation
            preStreamerCarStation = nil
            selectCarStation(restoreId)
        else
            preStreamerCarStation = nil
        end
    end
end

if type(RegisterNUICallback) == "function" then
    RegisterNUICallback("carRadioReady", function(_data, cb)
        carUiReady = true
        if carPendingOpen ~= nil and not carPendingOpen.sent then
            if not checkCarRadioTimeout() then
                dispatchCarRadioOpen(carPendingOpen)
            end
        end
        if type(cb) == "function" then
            cb({ ok = true })
        end
    end)

    RegisterNUICallback("carRadioRendered", function(data, cb)
        local seq = type(data) == "table" and tonumber(data.seq) or 0
        if carWheelOpen and carPendingOpen ~= nil and carPendingOpen.seq == seq then
            if not isInVehicle() or otherNuiOwnsFocus() then
                closeCarRadioWheel("blocked_or_left")
                if type(cb) == "function" then
                    cb({ ok = false })
                end
                return
            end
            carRenderedSeq = seq
            carPendingOpen = nil
            if type(SetNuiFocus) == "function" then
                local okFocus, focused = pcall(SetNuiFocus, true, true)
                if not okFocus or focused == false then
                    closeCarRadioWheel("focus_refused")
                    if type(cb) == "function" then
                        cb({ ok = false, reason = "focus_refused" })
                    end
                    return
                end
            end
            carFocusOwned = true
            if type(cb) == "function" then
                cb({ ok = true })
            end
        else
            if type(SendNUIMessage) == "function" then
                pcall(SendNUIMessage, { action = "carRadioClose", seq = seq })
            end
            if type(cb) == "function" then
                cb({ ok = false, reason = "stale_seq" })
            end
        end
    end)

    RegisterNUICallback("carRadioPick", function(data, cb)
        local seq = type(data) == "table" and tonumber(data.seq) or nil
        if not carWheelOpen or (seq ~= nil and seq ~= carOpenSeq) then
            if type(cb) == "function" then
                cb({ ok = false, reason = "stale_seq" })
            end
            return
        end
        local id = type(data) == "table" and tostring(data.id or "") or ""
        closeCarRadioWheel("pick")
        if id == "comms_radio" then
            openRadioUi()
        else
            selectCarStation(id)
        end
        if type(cb) == "function" then
            cb({ ok = true })
        end
    end)

    RegisterNUICallback("carRadioClose", function(data, cb)
        local seq = type(data) == "table" and tonumber(data.seq) or nil
        if seq ~= nil and seq ~= carOpenSeq then
            if type(cb) == "function" then
                cb({ ok = false, reason = "stale_seq" })
            end
            return
        end
        closeCarRadioWheel("ui_close")
        if type(cb) == "function" then
            cb({ ok = true })
        end
    end)
end

if type(OnTick) == "function" then
    OnTick(function()
        if carWheelOpen and not isInVehicle() then
            closeCarRadioWheel("left_vehicle")
        end
    end)
end

if type(AddEventHandler) == "function" then
    AddEventHandler("americasm:streamer:changed", function(enabled)
        applyStreamerModeState(enabled)
    end)
    AddEventHandler("onResourceStop", function(resName)
        if resName == "americasm-voice-ui" then
            closeCarRadioWheel("resource_stop")
            if type(lib) == "table" then
                if type(lib.getOpenContextMenu) == "function" and lib.getOpenContextMenu() == "americasm_radio_menu" then
                    lib.hideContext(false)
                end
                if type(lib.closeInputDialog) == "function" then
                    pcall(lib.closeInputDialog)
                end
            end
        end
    end)
end

RegisterCommand("radiomenu", function(_src, _args)
    openRadioUi()
end, false)

RegisterNetEvent("cta:voice:openRadio", function()
    openRadioUi()
end)

RegisterNetEvent("cta:voice:radioResult", function(ok, msg)
    if ok == true then
        lastRadioError = nil
        return
    end
    local reason = tostring(msg or "Unable to tune radio channel")
    lastRadioError = reason
    notify(reason, "error")
end)

-- Phone calls: the server routes call audio; here the other party is heard directly (not
-- placed in the world) while the call is connected.
local callPeer = nil

local function setCallListen(peer)
    if callPeer ~= nil and callPeer ~= peer then
        TriggerEvent("__americasm:voice:listen", callPeer, -1.0, false)
    end
    callPeer = peer
    if peer ~= nil then
        TriggerEvent("__americasm:voice:listen", peer, 1.0, false)
    end
end

RegisterNetEvent("cta:voice:callState", function(st)
    if type(st) ~= "table" then
        return
    end
    setCallListen(st.state == "active" and tonumber(st.peer) or nil)
    TriggerEvent("americasm:voice:callState", st)
    if st.state == "ringing" and st.outgoing ~= true then
        pcall(TriggerEvent, "cta:ui:chatMessage", "Phone", "Incoming call from " .. tostring(st.peer) .. " - /answer or /hangup")
    end
end)

RegisterNetEvent("cta:voice:stateUpdated", function(st)
    if type(st) ~= "table" then
        return
    end
    local prevConfirmed = confirmedRangeIdx
    local wasPending = pendingRangeIdx ~= nil
    local _, idx = FindVoiceRangeById(st.range_id)
    if idx ~= nil then
        confirmedRangeIdx = idx
    end
    pendingRangeIdx = nil
    if st.locked ~= nil then
        rangeLocked = (st.locked == true)
    end
    if st.denied == true then
        deniedReason = tostring(st.reason or "voice range change denied")
        notify("Voice Range Denied: " .. deniedReason, "error")
    else
        deniedReason = nil
        if idx ~= nil and (wasPending or idx ~= prevConfirmed) then
            local spec = specAt(confirmedRangeIdx)
            notify("Voice Range: " .. spec.label .. " (" .. tostring(spec.meters) .. "m)", "info")
        end
    end
    local nextFreq = tonumber(st.radio_freq) or 0
    if nextFreq ~= activeRadioFreq then
        activeRadioFreq = nextFreq
        lastRadioError = nil
        if activeRadioFreq > 0 then
            notify("Radio Channel: " .. tostring(activeRadioFreq), "success")
        else
            notify("Radio OFF (3D Proximity)", "info")
        end
    end
    if type(st.car_station) == "string" and st.car_station ~= "" then
        if streamerMuted and st.car_station ~= "off" then
            preStreamerCarStation = st.car_station
            activeCarStation = "off"
            TriggerServerEvent("cta:voice:setCarStation", "off")
        else
            activeCarStation = st.car_station
        end
    end
end)

if type(AddStateBagChangeHandler) == "function" then
    AddStateBagChangeHandler("player:voice_mode", nil, function(bag, _key, val)
        local me = GetLocalPlayerServerId()
        if not me or bag ~= "player:" .. tostring(me) then return end
        local _, idx = FindVoiceRangeById(val)
        if idx ~= nil then
            confirmedRangeIdx = idx
            pendingRangeIdx = nil
        end
    end)
    AddStateBagChangeHandler("player:voice_range_locked", nil, function(bag, _key, val)
        local me = GetLocalPlayerServerId()
        if not me or bag ~= "player:" .. tostring(me) then return end
        rangeLocked = (val == true)
        if rangeLocked then
            pendingRangeIdx = nil
        end
    end)
end

exports("RequestVoiceRange", function(rangeId)
    return requestRangeById(rangeId)
end)

exports("SetVoiceTxState", function(active)
    transmitting = (active == true)
    return transmitting
end)

exports("GetVoiceHudState", function()
    local effective = specAt(effectiveRangeIdx())
    local confirmed = specAt(confirmedRangeIdx)
    local pendingSpec = pendingRangeIdx and VoiceUiConfig.ranges[pendingRangeIdx] or nil
    return {
        range_id = effective.id,
        label = effective.label,
        meters = effective.meters,
        confirmed_range_id = confirmed.id,
        pending_range_id = pendingSpec and pendingSpec.id or nil,
        pending = pendingRangeIdx ~= nil,
        range_locked = rangeLocked,
        denied_reason = deniedReason,
        radio_freq = activeRadioFreq,
        ptt_key_down = pttKeyDown,
        transmitting = transmitting,
        talking = transmitting,
        active_car_station = activeCarStation,
        car_wheel_open = carWheelOpen,
        streamer_muted = streamerMuted,
        last_radio_error = lastRadioError,
    }
end)

exports("SelectCarStation", function(stationId)
    return selectCarStation(stationId)
end)

AddEventHandler("onResourceStart", function(resName)
    if resName == "americasm-voice-ui" then
        if isCoreUiStreamerActive() then
            applyStreamerModeState(true)
        end
        TriggerServerEvent("cta:voice:requestSync")
        print("americasm-voice-ui client v2 HUD ready (F11 range cycle, P comms radio, /radio; Q in a car opens the game radio)")
    end
end)
