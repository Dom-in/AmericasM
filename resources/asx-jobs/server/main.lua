-- Duty permissions and route jobs (deliveries, trucking, taxi fares).

local C = ASXJobsConfig
local granted = {}   -- src -> { principal, group }
local shifts = {}    -- src -> { stop, drops, earned, at, x, y, z }

-- Duty ------------------------------------------------------------------------------------------

local function groupOf(job)
    return "asx.duty." .. job
end

for job, perms in pairs(C.dutyPermissions) do
    for _, perm in ipairs(perms) do
        pcall(AddAce, groupOf(job), perm, true)
    end
end

local function revoke(src)
    local g = granted[src]
    if g then
        pcall(RemovePrincipal, g.principal, g.group)
        granted[src] = nil
    end
end

--- Gives the job's duty permissions to an on-duty player and takes them away otherwise.
local function sync(src, job)
    revoke(src)
    if type(job) ~= "table" or not job.onduty or C.dutyPermissions[job.name] == nil then
        return
    end
    local id = GetPlayerIdentifier(src)
    if type(id) ~= "string" or id == "" then
        return
    end
    local g = { principal = "identifier." .. id, group = groupOf(job.name) }
    if pcall(AddPrincipal, g.principal, g.group) then
        granted[src] = g
    end
end

AddEventHandler("asx:setJob", function(src, job)
    sync(tonumber(src), job)
end)

AddEventHandler("asx:playerLoaded", function(src, snap)
    sync(tonumber(src), type(snap) == "table" and snap.job or nil)
end)

AddEventHandler("asx:playerLogout", function(src)
    revoke(tonumber(src))
    shifts[tonumber(src)] = nil
end)

AddEventHandler("playerDropped", function()
    local src = tonumber(source)
    if src then
        revoke(src)
        shifts[src] = nil
    end
end)

AddEventHandler("onResourceStop", function(name)
    if name == GetCurrentResourceName() then
        for src in pairs(granted) do
            revoke(src)
        end
    end
end)

-- Route jobs ------------------------------------------------------------------------------------

local function nextStop(route, prev)
    local n = #route.stops
    local i = math.random(1, n)
    if i == prev then
        i = i % n + 1
    end
    return i
end

--- What the next stop pays: the flat pay plus perMetre over the straight line from the last stop.
local function payFor(route, s)
    local stop = route.stops[s.stop]
    local from = route.stops[s.from]
    local dist = from and math.sqrt((stop.x - from.x) ^ 2 + (stop.y - from.y) ^ 2 + (stop.z - from.z) ^ 2) or 0
    return math.floor(route.pay + (route.perMetre or 0) * dist)
end

local function publicShift(s)
    local route = C.routes[s.kind]
    local stop = route.stops[s.stop]
    return {
        kind = s.kind, label = route.label,
        stop = { label = stop.label, x = stop.x, y = stop.y, z = stop.z },
        drops = s.drops, earned = s.earned, pay = payFor(route, s),
    }
end

local function onDutyAs(src, job)
    local p = ASX.GetPlayerFromId(src)
    local j = p and p.getJob()
    return type(j) == "table" and j.name == job and j.onduty == true
end

for kind, route in pairs(C.routes) do
    local tag = "asx:jobs:" .. kind

    lib.callback.register(tag .. ":start", function(src)
        if not lib.throttle("asx:jobs:route", src, 4, 1) then
            return { ok = false, error = "slow down" }
        end
        if ASX.GetPlayerFromId(src) == nil then
            return { ok = false, error = "no character loaded" }
        end
        if route.job and not onDutyAs(src, route.job) then
            return { ok = false, error = "go on duty first" }
        end
        local s = shifts[src]
        if s and s.kind == kind then
            return { ok = true, shift = publicShift(s) }
        end
        if s then
            return { ok = false, error = "finish your " .. C.routes[s.kind].label:lower() .. " shift first" }
        end
        local x, y, z = GetPlayerCoords(src)
        local first = nextStop(route, nil)
        shifts[src] = { kind = kind, stop = first, from = nil, drops = 0, earned = 0, at = os.time(), x = x, y = y, z = z }
        return { ok = true, shift = publicShift(shifts[src]) }
    end)

    lib.callback.register(tag .. ":stop", function(src)
        local s = shifts[src]
        if s == nil or s.kind ~= kind then
            return { ok = true, drops = 0, earned = 0 }
        end
        shifts[src] = nil
        return { ok = true, drops = s.drops, earned = s.earned }
    end)

    lib.callback.register(tag .. ":drop", function(src)
        if not lib.throttle("asx:jobs:route", src, 4, 1) then
            return { ok = false, error = "slow down" }
        end
        local s = shifts[src]
        if s == nil or s.kind ~= kind then
            return { ok = false, error = "start a shift first" }
        end
        if route.job and not onDutyAs(src, route.job) then
            shifts[src] = nil
            return { ok = false, error = "go on duty first" }
        end
        local stop = route.stops[s.stop]
        local x, y, z = GetPlayerCoords(src)
        if not tonumber(x) then
            return { ok = false, error = "try again" }
        end
        local dx, dy, dz = x - stop.x, y - stop.y, z - stop.z
        if dx * dx + dy * dy + dz * dz > route.reach ^ 2 then
            return { ok = false, error = "this is not the stop" }
        end
        if route.vehicle and IsPlayerInVehicle(src) ~= true then
            return { ok = false, error = "arrive in a vehicle" }
        end
        -- An arrival faster than any vehicle could drive is not paid.
        local travelled = math.sqrt((x - s.x) ^ 2 + (y - s.y) ^ 2 + (z - s.z) ^ 2)
        local elapsed = os.time() - s.at + 1 -- whole seconds, so allow one more
        if travelled > route.maxSpeed * math.max(elapsed, 0.001) + route.reach then
            shifts[src] = nil
            print(("[asx-jobs] %s shift of %d ended: %.0f m in %.1f s"):format(kind, src, travelled, elapsed))
            return { ok = false, error = "this stop could not be confirmed" }
        end
        local pay = payFor(route, s)
        local ok, err = ASX.core("AddMoney", src, "bank", pay, route.label .. ": " .. stop.label)
        if not ok then
            return { ok = false, error = err == "busy" and "busy" or "payment failed" }
        end
        s.drops, s.earned = s.drops + 1, s.earned + pay
        s.from, s.stop, s.at, s.x, s.y, s.z = s.stop, nextStop(route, s.stop), os.time(), x, y, z
        return { ok = true, paid = pay, shift = publicShift(s) }
    end)
end

--- The player's current route shift (any kind): next stop, drops done, earned.
exports("GetRoute", function(src)
    local s = shifts[tonumber(src)]
    return s and publicShift(s) or nil
end)

--- The player's current delivery shift, nil during another kind of shift.
exports("GetDelivery", function(src)
    local s = shifts[tonumber(src)]
    return s and s.kind == "delivery" and publicShift(s) or nil
end)

--- True when the player holds a permission (duty permissions included).
exports("Can", function(src, perm)
    local ok, allowed = pcall(IsPlayerAceAllowed, tonumber(src) or -1, tostring(perm))
    return ok and allowed == true
end)
