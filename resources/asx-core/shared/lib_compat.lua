-- Fills the americasm-lib helpers ASX uses when the running platform build lacks them. Each one
-- is defined only if missing, so a newer americasm-lib always wins.

lib = lib or {}

if type(lib.throttle) ~= "function" then
    local buckets = {}
    --- Token bucket per name and player: `burst` calls at once, refilled at `perSec`.
    function lib.throttle(name, playerId, burst, perSec)
        local pid = tonumber(playerId)
        if pid == nil or pid <= 0 then
            return true
        end
        local key, now = tostring(name) .. ":" .. pid, os.clock()
        local b = buckets[key]
        if b == nil then
            b = { tokens = burst or 5, at = now }
            buckets[key] = b
        else
            b.tokens = math.min(burst or 5, b.tokens + (now - b.at) * (perSec or 1))
            b.at = now
        end
        if b.tokens < 1 then
            return false
        end
        b.tokens = b.tokens - 1
        return true
    end
end

if type(lib.isAllowed) ~= "function" then
    function lib.isAllowed(playerId, perm)
        local ok, allowed = pcall(function()
            return exports["americasm-permissions"]:IsAllowed(playerId, perm)
        end)
        if ok then
            return allowed == true
        end
        return type(IsPlayerAceAllowed) == "function" and IsPlayerAceAllowed(playerId, perm) == true
    end
end

if type(lib.callback) ~= "table" then
    lib.callback = {
        register = function(name, handler)
            return RegisterServerCallback(name, handler)
        end,
        trigger = function(name, cb, ...)
            return TriggerServerCallback(name, cb, ...)
        end,
        await = function(name, ...)
            local ok, res = AwaitServerCallback(name, 10000, ...)
            if not ok then
                return nil, res
            end
            return res, true
        end,
    }
end

-- Client proximity points: one sleeping thread checks distance at a rate that slows with range.
if type(lib.points) ~= "table" and type(AwaitServerCallback) == "function" then
    local points, nextId, running = {}, 0, false
    local function tick()
        while next(points) ~= nil do
            local x, y, z = GetPlayerCoords()
            local nearest = math.huge
            if x ~= nil then
                for _, p in pairs(points) do
                    local dx, dy, dz = x - p.coords.x, y - p.coords.y, z - p.coords.z
                    local d = math.sqrt(dx * dx + dy * dy + dz * dz)
                    p.currentDistance = d
                    nearest = math.min(nearest, d - p.distance)
                    local inside = d <= p.distance
                    if inside and not p.inside then
                        p.inside = true
                        if p.onEnter then pcall(p.onEnter, p) end
                    elseif not inside and p.inside then
                        p.inside = false
                        if p.onExit then pcall(p.onExit, p) end
                    end
                    if inside and p.nearby then pcall(p.nearby, p) end
                end
            end
            Wait(nearest <= 0 and 0 or (nearest < 20 and 250 or 1000))
        end
        running = false
    end
    lib.points = {}
    function lib.points.new(data)
        nextId = nextId + 1
        local p = data
        p.id, p.inside = nextId, false
        function p.remove(self)
            points[(self or p).id] = nil
        end
        points[p.id] = p
        if not running then
            running = true
            CreateThread(tick)
        end
        return p
    end
end
