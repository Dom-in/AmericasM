-- Client-side NUI keybind & event bridge for americasm-core-ui.
-- NOTE: Character Creator opens ONLY on first login when character is unlocked;
-- Clothing/Barber shops open ONLY inside server-verified ShopZones (never via /appearance or F10).
-- Single chat owner per profile: native DX12 overlay owns chat by default (`"native"`).
-- Set `GlobalState.chat_ui_owner = "nui"` to route chat exclusively through core-ui NUI.

local MAX_CHAT_BYTES = 256
local nuiChatOpen = false

local function getChatOwner()
    if type(GlobalState) == "table" and GlobalState.chat_ui_owner == "nui" then
        return "nui"
    end
    return "native"
end

local function isNuiChatOwner()
    return getChatOwner() == "nui"
end

local function normalizeChatText(raw)
    if type(SanitizeChatText) == "function" then
        return SanitizeChatText(raw)
    end
    local s = tostring(raw or "")
    s = string.gsub(s, "[%c]+", " ")
    s = string.gsub(s, "^%s+", "")
    s = string.gsub(s, "%s+$", "")
    if #s > MAX_CHAT_BYTES then
        if type(utf8) == "table" and type(utf8.offset) == "function" then
            local firstExcluded = utf8.offset(s, 0, MAX_CHAT_BYTES + 1)
            if firstExcluded and firstExcluded > 1 then
                s = string.sub(s, 1, firstExcluded - 1)
            else
                s = string.sub(s, 1, MAX_CHAT_BYTES)
            end
        else
            s = string.sub(s, 1, MAX_CHAT_BYTES)
        end
    end
    return s
end

local function releaseFocus()
    nuiChatOpen = false
    if type(SetNuiFocus) == "function" then
        pcall(SetNuiFocus, false, false)
    end
end

local function syncChatModeToNui()
    local owner = getChatOwner()
    if owner ~= "nui" and nuiChatOpen then
        releaseFocus()
    end
    if type(SendNUIMessage) == "function" then
        pcall(SendNUIMessage, {
            type = "chat:mode",
            owner = owner,
        })
    end
end

if type(RegisterCommand) == "function" then
    RegisterCommand("+cta_chat", function()
        if not isNuiChatOwner() then
            return
        end
        nuiChatOpen = true
        if type(SendNUIMessage) == "function" then
            pcall(SendNUIMessage, {
                type = "chat:open",
                owner = "nui",
            })
        end
        if type(SetNuiFocus) == "function" then
            pcall(SetNuiFocus, true, true)
        end
    end, false)
end

if type(RegisterKeyMapping) == "function" then
    RegisterKeyMapping("+cta_chat", "Open Multiplayer Chat", "keyboard", "T")
end

if type(RegisterNUICallback) == "function" then
    RegisterNUICallback("ui:close", function(_data, cb)
        releaseFocus()
        if type(cb) == "function" then
            cb({ ok = true })
        end
    end)

    RegisterNUICallback("chat:send", function(data, cb)
        releaseFocus()
        if not isNuiChatOwner() then
            if type(cb) == "function" then
                cb({ ok = false, reason = "inactive_chat_owner" })
            end
            return
        end
        local raw = type(data) == "table" and data.message or ""
        local cleaned = normalizeChatText(raw)
        if cleaned == "" then
            if type(cb) == "function" then
                cb({ ok = false, reason = "empty" })
            end
            return
        end
        if type(TriggerServerEvent) == "function" then
            pcall(TriggerServerEvent, "cta:chat:say", cleaned)
        end
        if type(cb) == "function" then
            cb({ ok = true, delivered = true })
        end
    end)
end

RegisterNetEvent("cta:ui:chatMessage", function(sender, text)
    local who = tostring(sender or "Server")
    local body = normalizeChatText(text)
    if isNuiChatOwner() and type(SendNUIMessage) == "function" then
        pcall(SendNUIMessage, {
            type = "chat:message",
            sender = who,
            text = body,
        })
    end
    print("[Chat] " .. who .. ": " .. body)
end)

RegisterNetEvent("cta:ui:shopZoneChanged", function(zoneId, zoneKind)
    GlobalState.client_shop_zone = tostring(zoneId or "") .. ":" .. tostring(zoneKind or "")
end)

if type(AddStateBagChangeHandler) == "function" then
    AddStateBagChangeHandler("chat_ui_owner", "global", function()
        syncChatModeToNui()
    end)
end

if type(AddEventHandler) == "function" then
    AddEventHandler("onResourceStart", function(resName)
        if resName == "americasm-core-ui" then
            syncChatModeToNui()
        end
    end)
    AddEventHandler("onResourceStop", function(resName)
        if resName == "americasm-core-ui" then
            releaseFocus()
        end
    end)
end

if type(exports) == "function" then
    exports("GetChatOwner", getChatOwner)
    exports("IsNuiChatActive", isNuiChatOwner)
end
