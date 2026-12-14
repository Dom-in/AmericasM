-- Client-side `/resmon` developer telemetry overlay controller (V2 Flat Industrial HUD strip).

local overlayVisible = false
local lastSnapshot = nil
local clientTickPeakMs = 0.0
local clientTickSamples = 0
local clientTickSumMs = 0.0
local lastWindowPeakMs = 0.0
local lastWindowSamples = 0
local windowElapsedMs = 0.0
local SAMPLE_WINDOW_MS = 2000.0

local function renderResmonHud(summary)
    if type(lib) == "table" and type(lib.showTextUI) == "function" then
        lib.showTextUI(summary, { key = "RESMON" })
    elseif ShowHelpText then
        ShowHelpText(summary)
    end
end

local function hideResmonHud()
    if type(lib) == "table" and type(lib.hideTextUI) == "function" then
        lib.hideTextUI()
    end
    if ShowHelpText then
        ShowHelpText("Resmon overlay hidden.")
    end
end

RegisterNetEvent("cta:resmon:toggle", function(snap)
    overlayVisible = not overlayVisible
    if type(snap) == "table" then
        lastSnapshot = snap
    end
    if overlayVisible then
        renderResmonHud(FormatResmonSummary(lastSnapshot))
    else
        hideResmonHud()
    end
end)

RegisterNetEvent("cta:resmon:snapshot", function(snap)
    if type(snap) == "table" then
        lastSnapshot = snap
        if overlayVisible then
            renderResmonHud(FormatResmonSummary(lastSnapshot))
        end
    end
end)

local function shouldStreamClientSamples()
    if overlayVisible then
        return true
    end
    return type(GlobalState) == "table" and GlobalState.resmon_client_sampling == true
end

OnTick(function(dtMs)
    local dt = tonumber(dtMs)
    if ResmonIsFiniteNumber(dt) and dt >= 0.0 and dt <= 10000.0 then
        clientTickSamples = clientTickSamples + 1
        clientTickSumMs = clientTickSumMs + dt
        windowElapsedMs = windowElapsedMs + dt
        if dt > clientTickPeakMs then
            clientTickPeakMs = dt
        end
        -- Opt-in 0.5 Hz compact client Lua telemetry report (<= 128 B) when resmon UI/sampling is active.
        -- Always reset per-window counters so peak/avg reflect the latest 2s window instead of boot hitches.
        if windowElapsedMs >= SAMPLE_WINDOW_MS then
            local avgUs = math.floor((clientTickSumMs / math.max(1, clientTickSamples)) * 1000.0)
            local peakUs = math.floor(clientTickPeakMs * 1000.0)
            lastWindowPeakMs = clientTickPeakMs
            lastWindowSamples = clientTickSamples
            clientTickSamples = 0
            clientTickSumMs = 0.0
            clientTickPeakMs = 0.0
            windowElapsedMs = 0.0
            if shouldStreamClientSamples() and type(TriggerServerEvent) == "function" then
                TriggerServerEvent("resmon:client_sample", avgUs, peakUs, 0)
            end
        end
    end
end)

exports("IsResmonVisible", function()
    return overlayVisible
end)

exports("GetClientTelemetry", function()
    return {
        visible = overlayVisible,
        clientTickPeakMs = (clientTickSamples > 0) and clientTickPeakMs or lastWindowPeakMs,
        clientTickSamples = (clientTickSamples > 0) and clientTickSamples or lastWindowSamples,
        lastServerSnapshot = lastSnapshot,
    }
end)

AddEventHandler("onResourceStart", function(resName)
    if resName == "americasm-resmon" then
        print("americasm-resmon client v2 overlay ready")
    end
end)

AddEventHandler("onResourceStop", function(resName)
    if resName == "americasm-resmon" then
        if overlayVisible then
            overlayVisible = false
            if type(lib) == "table" and type(lib.hideTextUI) == "function" then
                pcall(lib.hideTextUI)
            end
        end
    end
end)
