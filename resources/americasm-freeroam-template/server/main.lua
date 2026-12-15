-- Server-side sandboxed Lua 5.4 V2 freeroam template resource.

GlobalState.gamemode = FreeroamConfig.mode
GlobalState.motd = FreeroamConfig.welcomeMessage

RegisterNetEvent("freeroam:requestWelcome", function(_playerName)
    local src = tonumber(source)
    if type(src) ~= "number" or src ~= src or math.floor(src) ~= src or src < 1 or src > 65535 then
        return
    end
    if type(lib) == "table" and type(lib.throttle) == "function" and not lib.throttle("freeroam:welcome", src, 2, 0.2) then
        return
    end
    local resolvedName = nil
    if type(GetPlayerName) == "function" then
        local ok, name = pcall(GetPlayerName, src)
        if ok and type(name) == "string" and name ~= "" then
            resolvedName = string.sub(string.gsub(name, "[%c]", " "), 1, 48)
        end
    end
    if resolvedName == nil then
        resolvedName = "Player #" .. tostring(src)
    end
    local msg = FreeroamConfig.welcomeMessage .. " (" .. resolvedName .. ")"
    TriggerClientEvent("freeroam:welcome", src, msg)
end)

exports("getWelcomeMessage", function()
    return FreeroamConfig.welcomeMessage
end)

AddEventHandler("onResourceStart", function(resName)
    if resName == "americasm-freeroam-template" then
        if type(lib) == "table" and type(lib.callback) == "table" and type(lib.callback.register) == "function" then
            lib.callback.register("americasm:freeroam:info", function(src)
                if src and src > 0 and type(lib.throttle) == "function" and not lib.throttle("freeroam:info", src, 6, 2) then
                    return {}
                end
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
