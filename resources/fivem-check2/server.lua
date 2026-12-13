local COOLDOWN_MS = 5000
local lastMysqlCheckMs = {}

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
        return IsPlayerAceAllowed(src, 'command.mysqlcheck') == true
    end
    return false
end

AddEventHandler('playerDropped', function(playerId)
    local pid = tonumber(playerId) or tonumber(source)
    if pid then
        lastMysqlCheckMs[pid] = nil
    end
end)

MySQL.ready(function()
    local greeting = MySQL.scalar.await('SELECT `text` FROM fivemcheck_greetings WHERE lang = ?', { 'en' })
    print(('[fivem-check2] MySQL ready, greeting from the imported .sql: %s'):format(tostring(greeting)))
end)

-- /mysqlcheck: restricted diagnostic command (admin ACE + 5s cooldown).
RegisterCommand('mysqlcheck', function(source)
    local src = tonumber(source)
    if type(src) ~= 'number' or src ~= src or math.floor(src) ~= src or src < 0 or src > 65535 then
        return
    end
    if not isAllowedCaller(src) then
        return
    end
    if src > 0 then
        local now = nowMs()
        local prev = lastMysqlCheckMs[src]
        if prev and now >= prev and (now - prev) < COOLDOWN_MS then
            return
        end
        lastMysqlCheckMs[src] = now
    end
    MySQL.insert('INSERT INTO fivemcheck_visits (player) VALUES (@player)', { ['@player'] = 'player' .. src }, function(id)
        MySQL.Async.fetchScalar('SELECT COUNT(*) FROM fivemcheck_visits WHERE player = @player', { ['@player'] = 'player' .. src }, function(count)
            print(('[fivem-check2] visit saved for player %d: insert id %s, %s visit(s) in total'):format(src, tostring(id), tostring(count)))
        end)
    end)
end, true)
