-- /fivemcheck: restricted diagnostic command (admin ACE + 5s cooldown).
local COOLDOWN_MS = 5000
local lastRunAtMs = {}

local function nowMs()
    if type(GetGameTimer) == 'function' then
        return GetGameTimer()
    end
    if type(os) == 'table' and type(os.clock) == 'function' then
        return math.floor(os.clock() * 1000)
    end
    return (os and os.time and os.time() or 0) * 1000
end

local function isAllowedCaller(src)
    if src == 0 then
        return true
    end
    if type(IsPlayerAceAllowed) == 'function' then
        return IsPlayerAceAllowed(src, 'command.fivemcheck') == true
    end
    return false
end

AddEventHandler('playerDropped', function(playerId)
    local pid = tonumber(playerId) or tonumber(source)
    if pid then
        lastRunAtMs[pid] = nil
    end
end)

RegisterCommand('fivemcheck', function(source)
    local src = tonumber(source)
    if not src or src ~= src or src < 0 or math.floor(src) ~= src then
        return
    end
    if not isAllowedCaller(src) then
        return
    end
    if src > 0 then
        local now = nowMs()
        local prev = lastRunAtMs[src]
        if prev and now >= prev and (now - prev) < COOLDOWN_MS then
            return
        end
        lastRunAtMs[src] = now
    end
    print(('[fivem-check] IsPrincipalAceAllowed(group.admin, command) = %s'):format(
        tostring(IsPrincipalAceAllowed('group.admin', 'command'))))
    if src > 0 then
        local ped = GetPlayerPed(src)
        print(('[fivem-check] NetworkGetEntityOwner(ped of player %d) = %s'):format(src, tostring(NetworkGetEntityOwner(ped))))
        local ok = SetPedComponentVariation(ped, 11, 3, 0, 0)
        print(('[fivem-check] server SetPedComponentVariation(top 3) queued = %s'):format(tostring(ok)))
        TriggerClientEvent('fivem-check:markers', src)
    end
end, true)
