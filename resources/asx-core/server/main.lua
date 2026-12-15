exports("SchemaState", ASXSchemaState)

local started = false

local function flushLoop()
    while true do
        Wait(math.max(10, ASXConfig.flushIntervalSeconds) * 1000)
        ASXChars.saveAll()
    end
end

local function decayLoop()
    while true do
        Wait(math.max(10, ASXConfig.decayIntervalSeconds) * 1000)
        for _, p in pairs(ASX.players) do
            for key, rate in pairs({ hunger = ASXConfig.hungerDecay, thirst = ASXConfig.thirstDecay }) do
                local v = p.metadata[key]
                if rate > 0 and type(v) == "number" and v > 0 then
                    p.metadata[key] = math.max(0, v - rate)
                    TriggerClientEvent("asx:setMetadata", p.source, key, p.metadata[key])
                end
            end
        end
    end
end

ASXOnSchemaReady(function()
    -- In a thread: the seeds may need more database calls than are left in this tick.
    CreateThread(function()
        ASXJobs.seed()
        ASXSociety.seed()
        started = true
        GlobalState.asx_ready = true
        TriggerEvent("asx:ready")
        ASX.log("ready")
        CreateThread(decayLoop)
        flushLoop()
    end)
end)

AddEventHandler("playerDropped", function(playerId)
    local src = ASX.pid(playerId) or ASX.pid(source)
    if src and ASX.players[src] then
        ASXChars.unload(src, "dropped")
    end
end)

AddEventHandler("onResourceStop", function(name)
    if name == GetCurrentResourceName() and started then
        local n = ASXChars.saveAll()
        GlobalState.asx_ready = false
        ASX.log(("saved %d character(s) on stop"):format(n))
    end
end)

exports("IsReady", function()
    return started
end)

RegisterCommand("asx_save", function(src)
    if src == 0 then
        CreateThread(function()
            ASX.log(("saved %d character(s)"):format(ASXChars.saveAll()))
        end)
    end
end, true)

ASXMigrate()
