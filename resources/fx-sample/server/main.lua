local MAX_PING_MSG_LEN = 64
local PING_COOLDOWN_MS = 1000
local lastPingAtMs = {}

local function nowMs()
  if type(GetGameTimer) == 'function' then
    return GetGameTimer()
  end
  if type(os) == 'table' and type(os.clock) == 'function' then
    return math.floor(os.clock() * 1000)
  end
  return (os and os.time and os.time() or 0) * 1000
end

AddEventHandler('playerDropped', function(playerId)
  local pid = tonumber(playerId) or tonumber(source)
  if pid then
    lastPingAtMs[pid] = nil
  end
end)

RegisterNetEvent('fxsample:ping', function(msg)
  local src = tonumber(source)
  if not src or src <= 0 then
    return
  end

  local now = nowMs()
  local prev = lastPingAtMs[src]
  if prev and now >= prev and (now - prev) < PING_COOLDOWN_MS then
    return
  end
  lastPingAtMs[src] = now

  local text = type(msg) == 'string' and msg or tostring(msg or '')
  if #text > MAX_PING_MSG_LEN then
    text = string.sub(text, 1, MAX_PING_MSG_LEN)
  end

  MySQL.scalar('SELECT 1', {}, function(v)
    TriggerClientEvent('fxsample:pong', src, text .. ' db=' .. tostring(v))
  end)
end)
