-- EMS treatment and the hospital check-in. The downed state itself belongs to
-- americasm-death-respawn: a revive goes through its RevivePlayer export, which checks the
-- medic's medical.revive permission (asx-jobs grants it on duty), distance and world.

local C = ASXEmsConfig

local function fail(text)
    return { ok = false, error = text }
end

local function isMedic(src)
    local p = ASX.GetPlayerFromId(src)
    local job = p and p.getJob()
    return type(job) == "table" and C.jobs[job.name] == true and job.onduty == true
end

local function medicsOnDuty()
    local n = 0
    for _, raw in ipairs(GetPlayers()) do
        if isMedic(tonumber(raw)) then
            n = n + 1
        end
    end
    return n
end

local function isDowned(src)
    local ok, v = pcall(function() return exports["americasm-death-respawn"]:IsDowned(src) end)
    return ok and v == true
end

local function distance2(a, b)
    local ax, ay, az = GetPlayerCoords(a)
    local bx, by, bz = GetPlayerCoords(b)
    if not (tonumber(ax) and tonumber(bx)) then
        return math.huge
    end
    return (ax - bx) ^ 2 + (ay - by) ^ 2 + (az - bz) ^ 2
end

--- The nearest other loaded player in the same world within reach; downed patients first.
local function nearestPatient(src)
    local best, bestD, bestDowned = nil, C.reach * C.reach, false
    local bucket = GetPlayerRoutingBucket(src)
    for _, raw in ipairs(GetPlayers()) do
        local id = tonumber(raw)
        if id and id ~= src and ASX.GetPlayerFromId(id) ~= nil and GetPlayerRoutingBucket(id) == bucket then
            local d = distance2(src, id)
            local downed = isDowned(id)
            if d <= C.reach * C.reach and ((downed and not bestDowned) or (downed == bestDowned and d <= bestD)) then
                best, bestD, bestDowned = id, d, downed
            end
        end
    end
    return best, bestDowned
end

local function nameOf(src)
    local p = ASX.GetPlayerFromId(src)
    return p and p.getName() or ("#" .. tostring(src))
end

--- Bills the patient into the EMS company account. A failed bill does not undo the treatment.
local function bill(medic, patient, amount, label)
    if amount <= 0 then
        return false
    end
    local ok, r = pcall(function()
        return exports["asx-billing"]:SendBill(medic, patient, amount, label, true)
    end)
    return ok and type(r) == "table" and r.ok == true
end

--- Revives a downed patient or heals an injured one, whichever the nearest patient needs.
lib.callback.register("asx:ems:treat", function(src)
    if not lib.throttle("asx:ems", src, 4, 2) then
        return fail("slow down")
    end
    if ASX.GetPlayerFromId(src) == nil then
        return fail("no character loaded")
    end
    if not isMedic(src) then
        return fail("only medics on duty can treat people")
    end
    local patient, downed = nearestPatient(src)
    if patient == nil then
        return fail("nobody close enough")
    end
    if downed then
        local ok, r = pcall(function() return exports["americasm-death-respawn"]:RevivePlayer(src, patient) end)
        if not ok or type(r) ~= "table" or not r.ok then
            return fail(ok and type(r) == "table" and tostring(r.message) or "try again")
        end
        pcall(SetPlayerHealth, patient, C.fullHealth)
        local billed = bill(src, patient, C.reviveFee, "Treatment: revive")
        return { ok = true, treated = "revived", name = nameOf(patient), billed = billed and C.reviveFee or 0 }
    end
    local health = tonumber(GetPlayerHealth(patient))
    if health == nil then
        return fail("try again")
    end
    if health >= C.fullHealth then
        return fail(nameOf(patient) .. " does not need treatment")
    end
    pcall(SetPlayerHealth, patient, C.fullHealth)
    local billed = bill(src, patient, C.healFee, "Treatment: first aid")
    return { ok = true, treated = "healed", name = nameOf(patient), billed = billed and C.healFee or 0 }
end)

--- Heals the player at the hospital for a fee, while no medic (or too few) is on duty.
lib.callback.register("asx:ems:checkin", function(src)
    if not lib.throttle("asx:ems", src, 4, 2) then
        return fail("slow down")
    end
    local p = ASX.GetPlayerFromId(src)
    if p == nil then
        return fail("no character loaded")
    end
    local h = C.checkin
    local x, y, z = GetPlayerCoords(src)
    if not tonumber(x) or (x - h.x) ^ 2 + (y - h.y) ^ 2 + (z - h.z) ^ 2 > h.reach * h.reach then
        return fail("check in at the hospital desk")
    end
    if medicsOnDuty() >= h.checkinWhenMedicsBelow then
        return fail("a medic is on duty: ask them for help")
    end
    if isDowned(src) then
        return fail("you need a medic or /respawn")
    end
    -- Unknown health is never charged for.
    local health = tonumber(GetPlayerHealth(src))
    if health == nil then
        return fail("try again")
    end
    if health >= C.fullHealth then
        return fail("you do not need treatment")
    end
    local ok, err = ASX.core("SocietyDeposit", src, "ambulance", "bank", h.fee, "Hospital check-in")
    if not ok then
        return fail(err == "insufficient funds" and ("check-in costs $" .. h.fee .. " from your bank") or (err == "busy" and "busy" or "try again"))
    end
    pcall(SetPlayerHealth, src, C.fullHealth)
    return { ok = true, fee = h.fee }
end)

exports("MedicsOnDuty", medicsOnDuty)
