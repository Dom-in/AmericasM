-- Character selection. A player without a loaded character waits in a private routing bucket
-- until they pick, create or delete one. All checks happen here and in asx-core; the interface
-- only sends intents.

local selecting = {}

local function core(name, ...)
    return ASX.core(name, ...)
end

local function isDowned(src)
    local ok, downed = pcall(function()
        return exports["americasm-death-respawn"]:IsDowned(src)
    end)
    return ok and downed == true
end

--- Puts the player in their private selection bucket and returns their character cards.
local function openSelection(src)
    if core("IsPlayerLoaded", src) then
        return nil
    end
    selecting[src] = selecting[src] or 0
    if type(SetPlayerRoutingBucket) == "function" then
        pcall(SetPlayerRoutingBucket, src, ASXConfig.selectionBucketBase + src)
    end
    local list = core("ListCharacters", src)
    if type(list) ~= "table" then
        return { error = "your characters could not be loaded", retry = true }
    end
    selecting[src] = #list.characters
    list.selectionBucket = ASXConfig.selectionBucketBase + src
    return list
end

lib.callback.register("asx:multichar:list", function(src)
    if not lib.throttle("asx:multichar:list", src, 8, 2) then
        return { error = "slow down" }
    end
    if not core("IsReady") then
        return { error = "the server is still starting" }
    end
    return openSelection(src)
end)

lib.callback.register("asx:multichar:select", function(src, citizenid)
    if not selecting[src] or not lib.throttle("asx:multichar:act", src, 4, 1) then
        return { ok = false, error = "not selecting" }
    end
    local ok, res = core("LoadCharacter", src, citizenid)
    if not ok then
        return { ok = false, error = res }
    end
    selecting[src] = nil
    return { ok = true }
end)

--- Deletion needs the character's full name typed back, compared without case.
lib.callback.register("asx:multichar:delete", function(src, citizenid, typedName)
    if not selecting[src] or not lib.throttle("asx:multichar:act", src, 4, 1) then
        return { ok = false, error = "not selecting" }
    end
    local list = core("ListCharacters", src)
    local target
    for _, c in ipairs((type(list) == "table" and list.characters) or {}) do
        if c.citizenid == citizenid then
            target = c
        end
    end
    if target == nil then
        return { ok = false, error = "unknown character" }
    end
    local expected = (target.firstname .. " " .. target.lastname):lower()
    if type(typedName) ~= "string" or typedName:lower():gsub("^%s+", ""):gsub("%s+$", "") ~= expected then
        return { ok = false, error = "type the full name to confirm" }
    end
    local ok, err = core("DeleteCharacter", src, citizenid)
    if not ok then
        return { ok = false, error = err }
    end
    return { ok = true, list = openSelection(src) }
end)

-- asx-identity asks this after a new character spawns, so the selection state ends there too.
exports("EndSelection", function(src)
    selecting[tonumber(src) or 0] = nil
    return true
end)

-- The routing bucket a player is in now (checks and admin tools).
exports("RoutingBucketOf", function(src)
    return GetPlayerRoutingBucket(tonumber(src) or 0)
end)

exports("IsSelecting", function(src)
    return selecting[tonumber(src) or 0] ~= nil
end)

-- How many characters the selection screen last listed (asx-identity: is this the first one?).
exports("CharacterCount", function(src)
    return selecting[tonumber(src) or 0]
end)

--- /logout: back to character selection. Refused while downed, so it cannot cheat death.
ASX.RegisterCommand({ "logout", "switchcharacter" }, "user", function(xPlayer, _, showError)
    if xPlayer == nil then
        return showError("no character loaded")
    end
    if isDowned(xPlayer.source) then
        return showError("not while you are down")
    end
    local ok, err = core("UnloadCharacter", xPlayer.source, "switch")
    if not ok then
        return showError(err)
    end
    TriggerClientEvent("asx:multichar:open", xPlayer.source)
end, false, { help = "Return to character selection" })

AddEventHandler("playerDropped", function(playerId)
    selecting[tonumber(playerId) or tonumber(source) or 0] = nil
end)

-- asx-core restarted: everyone lost their character in memory, so everyone picks again.
AddEventHandler("asx:ready", function()
    for _, id in ipairs(GetPlayers()) do
        local src = tonumber(id)
        if src and not core("IsPlayerLoaded", src) then
            TriggerClientEvent("asx:multichar:open", src)
        end
    end
end)
