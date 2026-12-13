-- Client-side V2 Proximity & Radio Voice HUD controller (F11 range cycle + N push-to-talk + /radiomenu).

local confirmedRangeIdx = VoiceUiConfig.defaultRangeIndex
local pendingRangeIdx = nil
local rangeLocked = false
local deniedReason = nil
local activeRadioFreq = 0
local pttKeyDown = false
local transmitting = false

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

RegisterKeyMapping("+americasm_voice_range", "Cycle Voice Proximity Range", "keyboard", "F11")
RegisterKeyMapping("+americasm_voice_ptt", "Voice Push-to-Talk", "keyboard", "N")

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

RegisterCommand("radiomenu", function(_src, _args)
    if type(lib) == "table" and type(lib.inputDialog) == "function" then
        lib.inputDialog("Radio Frequency", {
            { type = "number", label = "Channel (0 = OFF, 1-9999)", default = activeRadioFreq },
        }, function(values)
            if type(values) == "table" and values[1] ~= nil then
                TriggerServerEvent("cta:voice:setRadio", tonumber(values[1]) or 0)
            end
        end)
    end
end, false)

RegisterNetEvent("cta:voice:requestRange", function(rangeId)
    requestRangeById(rangeId)
end)

RegisterNetEvent("cta:voice:txState", function(active)
    transmitting = (active == true)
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
        if activeRadioFreq > 0 then
            notify("Radio Channel: " .. tostring(activeRadioFreq), "success")
        else
            notify("Radio OFF (3D Proximity)", "info")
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
    }
end)

AddEventHandler("onResourceStart", function(resName)
    if resName == "americasm-voice-ui" then
        TriggerServerEvent("cta:voice:requestSync")
        print("americasm-voice-ui client v2 HUD ready (F11 range cycle, N push-to-talk, /radiomenu)")
    end
end)
