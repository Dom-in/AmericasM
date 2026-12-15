-- Client-side NUI controller for americasm-loadingscreen.
-- Forwards GlobalState["americasm:loading_screen"] branding and connection progress
-- into ui/loading.html via SendNUIMessage so server owners can drop in custom HTML/CSS/JS.

local BAG_KEY = "americasm:loading_screen"
local isShutdown = false
local rulesFocusOwned = false

local function releaseRulesFocus(force)
    local hadFocus = rulesFocusOwned
    rulesFocusOwned = false
    if (hadFocus or force == true) and type(SetNuiFocus) == "function" then
        pcall(SetNuiFocus, false, false)
    end
end

local function collectCompanionList(prefix)
    local items = {}
    if type(GlobalState) ~= "table" then
        return items
    end
    for i = 0, 7 do
        local v = GlobalState[prefix .. tostring(i)]
        if type(v) == "string" and #v > 0 then
            items[#items + 1] = v
        end
    end
    return items
end

local function pushBrandingToNui()
    if isShutdown or type(SendNUIMessage) ~= "function" then
        return
    end
    if type(GlobalState) ~= "table" then
        return
    end
    local raw = GlobalState[BAG_KEY]
    if type(raw) ~= "string" or #raw == 0 then
        return
    end
    SendNUIMessage({
        type = "loading:config",
        raw_json = raw,
        links_json = GlobalState[BAG_KEY .. ":links"] or "",
        tips = collectCompanionList(BAG_KEY .. ":tip:"),
        rules = collectCompanionList(BAG_KEY .. ":rule:"),
    })
end

local function shutdownLoadingScreen()
    if isShutdown then
        return
    end
    isShutdown = true
    if type(SendNUIMessage) == "function" then
        SendNUIMessage({ type = "loading:shutdown" })
    end
end

exports("ShutdownLoadingScreen", shutdownLoadingScreen)

AddEventHandler("americasm:loading:progress", function(stage, pct, synced, total)
    if isShutdown or type(SendNUIMessage) ~= "function" then
        return
    end
    SendNUIMessage({
        type = "loading:progress",
        stage = tostring(stage or "Connecting"),
        pct = tonumber(pct) or 0,
        synced = tonumber(synced) or 0,
        total = tonumber(total) or 0,
    })
end)

AddEventHandler("americasm:loading:shutdown", function()
    shutdownLoadingScreen()
end)

-- F08: Interactive Server Rules Gate NUI bridge.
-- Forwards server-authoritative rules prompts and state updates to ui/rules_gate.html
-- and relays explicit accept/decline callbacks back to the server.
if type(RegisterNetEvent) == "function" then
    RegisterNetEvent("americasm:rules:prompt")
    RegisterNetEvent("americasm:rules:state")
end

AddEventHandler("americasm:rules:prompt", function(rawJson)
    if type(SendNUIMessage) ~= "function" then
        return
    end
    if type(SetNuiFocus) == "function" then
        local okF, focused = pcall(SetNuiFocus, true, true)
        if okF and focused ~= false then
            rulesFocusOwned = true
        end
    else
        rulesFocusOwned = true
    end
    SendNUIMessage({
        type = "rules:prompt",
        raw_json = tostring(rawJson or ""),
    })
end)

AddEventHandler("americasm:rules:state", function(statusOrJson, payloadOrReason)
    if type(SendNUIMessage) ~= "function" then
        return
    end
    local raw = tostring(statusOrJson or "")
    local isJson = raw:sub(1, 1) == "{"
    local isTerminal = raw == "accepted" or raw == "declined" or raw == "closed" or raw == "dismissed"
        or (isJson and (
            raw:find('"status":"accepted"', 1, true) ~= nil
            or raw:find('"status": "accepted"', 1, true) ~= nil
            or raw:find('"status":"declined"', 1, true) ~= nil
            or raw:find('"status": "declined"', 1, true) ~= nil
        ))
    if isTerminal then
        releaseRulesFocus(true)
    end
    SendNUIMessage({
        type = "rules:state",
        raw_json = isJson and raw or "",
        status = isJson and "" or raw,
        reason = type(payloadOrReason) == "string" and payloadOrReason or "",
        prompt = type(payloadOrReason) == "table" and payloadOrReason or nil,
    })
end)

if type(RegisterNUICallback) == "function" then
    RegisterNUICallback("rulesAccept", function(data, cb)
        if type(TriggerServerEvent) == "function" and type(data) == "table" then
            local ver = math.floor(tonumber(data.version) or 0)
            local hash = tostring(data.content_hash or ""):gsub("[^%x]", "")
            TriggerServerEvent(
                "americasm:rules:accept",
                string.format('{"version":%d,"content_hash":"%s"}', ver, hash)
            )
        end
        if type(cb) == "function" then
            cb({ ok = true })
        end
    end)

    RegisterNUICallback("rulesDecline", function(data, cb)
        if type(TriggerServerEvent) == "function" then
            local ver = math.floor((type(data) == "table" and tonumber(data.version)) or 0)
            TriggerServerEvent("americasm:rules:decline", string.format('{"version":%d}', ver))
        end
        if type(cb) == "function" then
            cb({ ok = true })
        end
    end)
end

if type(AddStateBagChangeHandler) == "function" then
    AddStateBagChangeHandler(BAG_KEY, "global", function()
        pushBrandingToNui()
    end)
    AddStateBagChangeHandler(BAG_KEY .. ":links", "global", function()
        pushBrandingToNui()
    end)
end

AddEventHandler("onResourceStart", function(resName)
    if resName == "americasm-loadingscreen" then
        pushBrandingToNui()
        -- Client resources start only once the player is in the world (the native overlay draws
        -- the connect/loading screen itself), so release the full-screen frame right away.
        shutdownLoadingScreen()
        -- Pull any pending F08 rules prompt now that our client script & NUI listeners are active
        -- so prompts emitted during Welcome before resource download are never lost.
        if type(TriggerServerEvent) == "function" then
            TriggerServerEvent("americasm:rules:fetch")
        end
    end
end)

AddEventHandler("onResourceStop", function(resName)
    if resName == "americasm-loadingscreen" then
        releaseRulesFocus(true)
        shutdownLoadingScreen()
    end
end)

exports("IsRulesFocusActive", function()
    return rulesFocusOwned
end)
