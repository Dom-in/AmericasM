-- Duty permissions and deliveries.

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

-- Deliveries ------------------------------------------------------------------------------------

local function nextStop(prev)
    local n = #C.delivery.stops
    local i = math.random(1, n)
    if i == prev then
        i = i % n + 1
    end
    return i
end

local function publicShift(s)
    local stop = C.delivery.stops[s.stop]
    return { stop = { label = stop.label, x = stop.x, y = stop.y, z = stop.z }, drops = s.drops, earned = s.earned, pay = C.delivery.pay }
end

lib.callback.register("asx:jobs:delivery:start", function(src)
    if not lib.throttle("asx:jobs:delivery", src, 4, 1) then
        return { ok = false, error = "slow down" }
    end
    if ASX.GetPlayerFromId(src) == nil then
        return { ok = false, error = "no character loaded" }
    end
    if shifts[src] then
        return { ok = true, shift = publicShift(shifts[src]) }
    end
    local x, y, z = GetPlayerCoords(src)
    shifts[src] = { stop = nextStop(nil), drops = 0, earned = 0, at = os.time(), x = x, y = y, z = z }
    return { ok = true, shift = publicShift(shifts[src]) }
end)

lib.callback.register("asx:jobs:delivery:stop", function(src)
    local s = shifts[src]
    shifts[src] = nil
    return { ok = true, drops = s and s.drops or 0, earned = s and s.earned or 0 }
end)

lib.callback.register("asx:jobs:delivery:drop", function(src)
    if not lib.throttle("asx:jobs:delivery", src, 4, 1) then
        return { ok = false, error = "slow down" }
    end
    local s = shifts[src]
    if s == nil then
        return { ok = false, error = "start a delivery shift first" }
    end
    local stop = C.delivery.stops[s.stop]
    local x, y, z = GetPlayerCoords(src)
    if not tonumber(x) then
        return { ok = false, error = "try again" }
    end
    local dx, dy, dz = x - stop.x, y - stop.y, z - stop.z
    if dx * dx + dy * dy + dz * dz > C.delivery.reach ^ 2 then
        return { ok = false, error = "this is not the drop-off" }
    end
    -- A drop that arrives faster than any vehicle could drive is not paid.
    local travelled = math.sqrt((x - s.x) ^ 2 + (y - s.y) ^ 2 + (z - s.z) ^ 2)
    local elapsed = os.time() - s.at + 1 -- whole seconds, so allow one more
    if travelled > C.delivery.maxSpeed * math.max(elapsed, 0.001) + C.delivery.reach then
        shifts[src] = nil
        print(("[asx-jobs] delivery shift of %d ended: %.0f m in %.1f s"):format(src, travelled, elapsed))
        return { ok = false, error = "this delivery could not be confirmed" }
    end
    local ok, err = ASX.core("AddMoney", src, "bank", C.delivery.pay, "Delivery to " .. stop.label)
    if not ok then
        return { ok = false, error = err == "busy" and "busy" or "payment failed" }
    end
    s.drops, s.earned = s.drops + 1, s.earned + C.delivery.pay
    s.stop, s.at, s.x, s.y, s.z = nextStop(s.stop), os.time(), x, y, z
    return { ok = true, shift = publicShift(s) }
end)

exports("GetDelivery", function(src)
    local s = shifts[tonumber(src)]
    return s and publicShift(s) or nil
end)

--- True when the player holds a permission (duty permissions included).
exports("Can", function(src, perm)
    local ok, allowed = pcall(IsPlayerAceAllowed, tonumber(src) or -1, tostring(perm))
    return ok and allowed == true
end)
