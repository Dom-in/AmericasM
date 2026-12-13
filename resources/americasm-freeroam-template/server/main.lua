-- Server-side sandboxed Lua 5.4 V2 freeroam template resource.

GlobalState.gamemode = FreeroamConfig.mode
GlobalState.motd = FreeroamConfig.welcomeMessage

RegisterNetEvent("freeroam:requestWelcome", function(playerName)
    local pid = tonumber(source)
    if type(pid) ~= "number" or pid ~= pid or math.floor(pid) ~= pid or pid < 1 or pid > 65535 then
        return
    end
    if type(lib) == "table" and type(lib.throttle) == "function" and not lib.throttle("freeroam:welcome", pid, 3, 0.5) then
        return
    end
    local safeName = string.gsub(tostring(playerName or "Player"), "[%c]", " ")
    safeName = string.sub(safeName, 1, 64)
    local msg = FreeroamConfig.welcomeMessage .. " (" .. safeName .. ")"
    TriggerClientEvent("freeroam:welcome", pid, msg)
end)

exports("getWelcomeMessage", function()
    return FreeroamConfig.welcomeMessage
end)

AddEventHandler("onResourceStart", function(resName)
    if resName == "americasm-freeroam-template" then
        if type(lib) == "table" and type(lib.callback) == "table" and type(lib.callback.register) == "function" then
            lib.callback.register("americasm:freeroam:info", function(_src)
                return {
                    mode = FreeroamConfig.mode,
                    motd = FreeroamConfig.welcomeMessage,
                    weather = FreeroamConfig.defaultWeather,
                    players = GetPlayersCount(),
                }
            end)
        end
        print("americasm-freeroam-template v2 started (players=" .. tostring(GetPlayersCount()) .. ")")
    end
end)
