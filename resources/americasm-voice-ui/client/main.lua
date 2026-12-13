-- Client-side V2 Proximity & Radio Voice HUD controller (F11 range cycle + P radio menu + /radiomenu).

local currentRangeIdx = VoiceUiConfig.defaultRangeIndex
local activeRadioFreq = 0
local pttTalking = false
local lastRadioError = nil

local function notify(msg, kind)
    if type(lib) == "table" and type(lib.notify) == "function" then
        lib.notify({ title = "Voice", description = tostring(msg), type = kind or "info" })
    elseif ShowNotification then
        ShowNotification(tostring(msg))
    end
end

local function currentRangeSpec()
    return VoiceUiConfig.ranges[currentRangeIdx] or VoiceUiConfig.ranges[VoiceUiConfig.defaultRangeIndex]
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
    local spec = currentRangeSpec()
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
    currentRangeIdx = (currentRangeIdx % #VoiceUiConfig.ranges) + 1
    local spec = currentRangeSpec()
    TriggerServerEvent("cta:voice:setRange", spec.id)
    notify("Voice Range: " .. spec.label .. " (" .. tostring(spec.meters) .. "m)", "info")
end, false)

RegisterCommand("+americasm_radio", function(_src, _args)
    openRadioUi()
end, false)

RegisterCommand("-americasm_radio", function(_src, _args) end, false)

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

RegisterNetEvent("cta:voice:stateUpdated", function(st)
    if type(st) ~= "table" then
        return
    end
    local _, idx = FindVoiceRangeById(st.range_id)
    if idx ~= nil then
        currentRangeIdx = idx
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
end)

if type(AddStateBagChangeHandler) == "function" then
    AddStateBagChangeHandler("player:voice_mode", nil, function(bag, _key, val)
        local me = GetLocalPlayerServerId()
        if not me or bag ~= "player:" .. tostring(me) then return end
        local _, idx = FindVoiceRangeById(val)
        if idx ~= nil then
            currentRangeIdx = idx
        end
    end)
end

exports("GetVoiceHudState", function()
    local spec = currentRangeSpec()
    return {
        range_id = spec.id,
        label = spec.label,
        meters = spec.meters,
        radio_freq = activeRadioFreq,
        talking = pttTalking,
        last_radio_error = lastRadioError,
    }
end)

AddEventHandler("onResourceStart", function(resName)
    if resName == "americasm-voice-ui" then
        print("americasm-voice-ui client v2 HUD ready (F11 range cycle, P radio menu, /radio)")
    end
end)
