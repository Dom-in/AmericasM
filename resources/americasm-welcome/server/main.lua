-- Welcome card: shown once per player identity after they are in the world and done with the
-- character creator. The "seen" mark is kept in this resource's KVP, keyed by the player's
-- persistent identifier and the card version.

local POLL_MS = 2000
-- 30 minutes waiting for the character creator: a card shown earlier covers the creator.
local MAX_POLLS = 900
local online = {}
local pollGen = {}
local nextPollGen = 0
local throttleBuckets = {}
local throttleEntries = 0
local MAX_THROTTLE_ENTRIES = 4096

local function allowWelcomeEvent(bucketName, pid, burst, perSec)
    if type(os) ~= "table" or type(os.clock) ~= "function" then
        return true
    end
    local key = bucketName .. ":" .. tostring(pid)
    local now = os.clock()
    local b = throttleBuckets[key]
    if b == nil then
        if throttleEntries >= MAX_THROTTLE_ENTRIES then
            throttleBuckets = {}
            throttleEntries = 0
        end
        b = { tokens = burst, at = now }
        throttleBuckets[key] = b
        throttleEntries = throttleEntries + 1
    else
        b.tokens = math.min(burst, b.tokens + math.max(0, now - b.at) * perSec)
        b.at = now
    end
    if b.tokens < 1 then
        return false
    end
    b.tokens = b.tokens - 1
    return true
end

local function clearPlayerThrottle(pid)
    local suffix = ":" .. tostring(pid)
    for _, name in ipairs({ "ready", "request", "seen" }) do
        local key = name .. suffix
        if throttleBuckets[key] ~= nil then
            throttleBuckets[key] = nil
            throttleEntries = math.max(0, throttleEntries - 1)
        end
    end
end

local function parsePlayerId(raw)
    local n = tonumber(raw)
    if n == nil or n ~= n or n < 1 or n > 65535 or math.floor(n) ~= n then
        return nil
    end
    return n
end

local function enabled()
    local v = string.lower(GetConvar("amwelcome_enabled", "true"))
    return v ~= "false" and v ~= "0" and v ~= "off" and v ~= "no"
end

local function cardVersion()
    return string.sub(GetConvar("amwelcome_version", "1"), 1, 32)
end

local function seenKey(pid)
    local ident = nil
    if type(GetPlayerIdentifier) == "function" then
        local ok, value = pcall(GetPlayerIdentifier, pid)
        if ok and type(value) == "string" and value ~= "" then
            ident = value
        end
    end
    if ident == nil then
        return nil
    end
    return "seen:" .. string.sub(ident, 1, 96)
end

local function content()
    return {
        title = string.sub(GetConvar("amwelcome_title", WelcomeConfig.title), 1, 80),
        message = string.sub(GetConvar("amwelcome_message", WelcomeConfig.message), 1, 400),
        rules = SplitWelcomeList(GetConvar("amwelcome_rules", "")),
        link = string.sub(GetConvar("amwelcome_link", ""), 1, 120),
        keys = WelcomeConfig.keys,
    }
end

local function showTo(pid)
    TriggerClientEvent("americasm:welcome:show", pid, content())
    return true
end

local function alreadySeen(pid)
    local key = seenKey(pid)
    if key == nil or type(GetResourceKvpString) ~= "function" then
        return false
    end
    return GetResourceKvpString(key) == cardVersion()
end

-- The character exists once the server publishes its appearance bag (new players get it when
-- they leave the creator). Without the creator resource there is nothing to wait for.
local function resourceStarted(name)
    if type(GetResourceState) == "function" then
        local ok, state = pcall(GetResourceState, name)
        if ok and type(state) == "string" then
            return state == "started"
        end
    end
    return exports[name] ~= nil
end

local function characterReady(pid)
    if not resourceStarted("americasm-character-creator") then
        return true
    end
    return GetStateBag("player:" .. tostring(pid), "character:appearance") ~= nil
end

local function waitAndShow(pid, gen, polls)
    if online[pid] ~= true or pollGen[pid] ~= gen then
        return
    end
    if alreadySeen(pid) then
        return
    end
    if characterReady(pid) or polls >= MAX_POLLS then
        SetTimeout(WelcomeConfig.showDelayMs, function()
            if online[pid] == true and pollGen[pid] == gen and enabled() and not alreadySeen(pid) then
                showTo(pid)
            end
        end)
        return
    end
    SetTimeout(POLL_MS, function()
        waitAndShow(pid, gen, polls + 1)
    end)
end

local function startWaitAndShow(pid)
    if online[pid] ~= true or not enabled() or alreadySeen(pid) then
        return
    end
    nextPollGen = nextPollGen + 1
    local gen = nextPollGen
    pollGen[pid] = gen
    waitAndShow(pid, gen, 0)
end

AddEventHandler("playerJoining", function(playerId)
    local pid = parsePlayerId(playerId) or parsePlayerId(source)
    if pid == nil then
        return
    end
    online[pid] = true
    startWaitAndShow(pid)
end)

AddEventHandler("playerDropped", function(playerId)
    local pid = parsePlayerId(playerId) or parsePlayerId(source)
    if pid ~= nil then
        online[pid] = nil
        pollGen[pid] = nil
        clearPlayerThrottle(pid)
    end
end)

-- The client closed the card: remember it for this card version.
RegisterNetEvent("americasm:welcome:seen", function()
    local pid = parsePlayerId(source)
    if pid == nil or not allowWelcomeEvent("seen", pid, 2, 0.2) then
        return
    end
    local key = seenKey(pid)
    if key ~= nil then
        SetResourceKvp(key, cardVersion())
    end
end)

-- The client's copy of this resource has loaded. A card sent before that (a first join downloads
-- the resources after the server already saw the player join) never reached it, so show it now.
-- Restarting via startWaitAndShow supersedes any prior poll chain instead of stacking duplicates.
RegisterNetEvent("americasm:welcome:ready", function()
    local pid = parsePlayerId(source)
    if pid == nil or not allowWelcomeEvent("ready", pid, 2, 0.2) then
        return
    end
    if online[pid] == true and enabled() then
        startWaitAndShow(pid)
    end
end)

-- /welcome: show the card again on request.
RegisterNetEvent("americasm:welcome:request", function()
    local pid = parsePlayerId(source)
    if pid == nil or not allowWelcomeEvent("request", pid, 2, 0.2) then
        return
    end
    if enabled() then
        showTo(pid)
    end
end)

exports("ShowWelcome", function(src)
    local pid = parsePlayerId(src)
    return pid ~= nil and showTo(pid)
end)

exports("ResetSeen", function(src)
    local pid = parsePlayerId(src)
    local key = pid and seenKey(pid)
    if key == nil then
        return false
    end
    DeleteResourceKvp(key)
    return true
end)

exports("GetContent", function()
    return content()
end)

AddEventHandler("onResourceStart", function(resName)
    if resName ~= "americasm-welcome" then
        return
    end
    -- Players already online when the resource (re)starts are not shown the card again.
    if type(GetPlayers) == "function" then
        for _, raw in ipairs(GetPlayers()) do
            local pid = parsePlayerId(raw)
            if pid ~= nil then
                online[pid] = "restarted"
            end
        end
    end
    print("americasm-welcome ready (version " .. cardVersion() .. ", " .. (enabled() and "on" or "off") .. ")")
end)
