-- Client-side chat receiver, proximity filter & V2.3 synced emote bridge for americasm-chat.

local recentMessages = {}
local MAX_HISTORY = 50
local activeEmote = nil
local activeEmoteStartPos = nil
local activeEmoteStartHealth = nil
local emoteWatcherRunning = false
local MOVE_CANCEL_DIST_SQ = 0.35 * 0.35

local function pushHistory(sender, text)
    recentMessages[#recentMessages + 1] = {
        sender = tostring(sender),
        text = tostring(text),
        ts = os.time(),
    }
    if #recentMessages > MAX_HISTORY then
        table.remove(recentMessages, 1)
    end
end

local function notify(msg, kind)
    if type(lib) == "table" and type(lib.notify) == "function" then
        lib.notify({ description = tostring(msg), type = kind or "info" })
    elseif ShowNotification then
        ShowNotification(tostring(msg))
    end
end

local function stopActiveChatEmote(silent)
    if activeEmote == nil then
        return
    end
    activeEmote = nil
    activeEmoteStartPos = nil
    activeEmoteStartHealth = nil
    if type(StopEmote) == "function" then
        pcall(StopEmote)
    end
    if not silent then
        notify("Emote stopped.", "info")
    end
end

local function shouldCancelChatEmote()
    if activeEmote == nil then
        return false
    end
    if type(IsPlayerInVehicle) == "function" then
        local ok, inside = pcall(IsPlayerInVehicle)
        if ok and inside == true then return true end
    end
    if type(GetSelectedWeapon) == "function" then
        local okW, wep = pcall(GetSelectedWeapon)
        if okW and type(wep) == "number" and wep ~= 0 then return true end
    end
    if type(GetPlayerHealth) == "function" then
        local okH, hp = pcall(GetPlayerHealth)
        if okH and type(hp) == "number" and (hp <= 0 or (activeEmoteStartHealth ~= nil and hp < activeEmoteStartHealth)) then
            return true
        end
    end
    if activeEmoteStartPos ~= nil and type(GetPlayerCoords) == "function" then
        local okC, x, y, z = pcall(GetPlayerCoords)
        if okC and type(x) == "number" and type(y) == "number" and type(z) == "number" then
            local dx = x - activeEmoteStartPos.x
            local dy = y - activeEmoteStartPos.y
            local dz = z - activeEmoteStartPos.z
            if (dx * dx + dy * dy + dz * dz) > MOVE_CANCEL_DIST_SQ then
                return true
            end
        end
    end
    return false
end

local function ensureChatEmoteWatcher()
    if emoteWatcherRunning or type(CreateThread) ~= "function" or type(Wait) ~= "function" then
        return
    end
    emoteWatcherRunning = true
    CreateThread(function()
        while activeEmote ~= nil do
            Wait(100)
            if activeEmote ~= nil and shouldCancelChatEmote() then
                stopActiveChatEmote(true)
            end
        end
        emoteWatcherRunning = false
    end)
end

RegisterNetEvent("cta:chat:proximity", function(senderId, kind, formattedText, x, y, z, radius, nativeChat)
    pushHistory(kind, formattedText)
    print("[" .. string.upper(tostring(kind or "RP")) .. "] " .. tostring(formattedText))
    if nativeChat ~= true then
        notify(formattedText, "info")
    end
end)

RegisterNetEvent("cta:chat:appearanceRejected", function(reason)
    pushHistory("RP-LOCK", reason)
    print("[RP-LOCK] " .. tostring(reason))
    notify("[RP-LOCK] " .. tostring(reason), "warn")
end)

RegisterNetEvent("cta:chat:playEmote", function(name, dict, clip, flags)
    activeEmote = tostring(name or "emote")
    activeEmoteStartPos = nil
    activeEmoteStartHealth = nil
    if type(GetPlayerCoords) == "function" then
        local okC, x, y, z = pcall(GetPlayerCoords)
        if okC and type(x) == "number" and type(y) == "number" and type(z) == "number" then
            activeEmoteStartPos = { x = x, y = y, z = z }
        end
    end
    if type(GetPlayerHealth) == "function" then
        local okH, hp = pcall(GetPlayerHealth)
        if okH and type(hp) == "number" then
            activeEmoteStartHealth = hp
        end
    end
    if type(PlayEmote) == "function" then
        pcall(PlayEmote, tostring(dict or ""), tostring(clip or ""), tonumber(flags) or 1)
    end
    ensureChatEmoteWatcher()
    notify("Playing emote: " .. activeEmote .. " (/e c to cancel)", "info")
end)

RegisterNetEvent("cta:chat:stopEmote", function()
    stopActiveChatEmote(false)
end)

local function cancelSilent()
    stopActiveChatEmote(true)
end

AddEventHandler("americasm:player:ragdoll", cancelSilent)
AddEventHandler("americasm:player:combat", cancelSilent)
AddEventHandler("americasm:player:enteredVehicle", cancelSilent)
RegisterNetEvent("cta:death:downed", cancelSilent)

exports("getChatHistoryCount", function()
    return #recentMessages
end)

exports("isEmoteActive", function()
    return activeEmote ~= nil
end)

AddEventHandler("onResourceStart", function(resName)
    if resName == "americasm-chat" then
        print("americasm-chat client v2 ready (proximity RP chat + synced PlayEmote/StopEmote)")
    end
end)

AddEventHandler("onResourceStop", function(resName)
    if resName == "americasm-chat" then
        stopActiveChatEmote(true)
    end
end)
