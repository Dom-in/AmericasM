MySQL.ready(function()
    local greeting = MySQL.scalar.await('SELECT `text` FROM fivemcheck_greetings WHERE lang = ?', { 'en' })
    print(('[fivem-check2] MySQL ready, greeting from the imported .sql: %s'):format(tostring(greeting)))
end)

-- /mysqlcheck: writes a visit row and reads it back, oxmysql and mysql-async style.
local lastMysqlCheckAt = {}
RegisterCommand('mysqlcheck', function(source)
    local src = tonumber(source)
    if type(src) ~= 'number' or src ~= src or math.floor(src) ~= src or src < 0 or src > 65535 then
        return
    end
    local now = os.time()
    if src > 0 and now - (lastMysqlCheckAt[src] or 0) < 2 then
        return
    end
    lastMysqlCheckAt[src] = now
    MySQL.insert('INSERT INTO fivemcheck_visits (player) VALUES (@player)', { ['@player'] = 'player' .. src }, function(id)
        MySQL.Async.fetchScalar('SELECT COUNT(*) FROM fivemcheck_visits WHERE player = @player', { ['@player'] = 'player' .. src }, function(count)
            print(('[fivem-check2] visit saved for player %d: insert id %s, %s visit(s) in total'):format(src, tostring(id), tostring(count)))
        end)
    end)
end, false)
