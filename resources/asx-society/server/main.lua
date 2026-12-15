-- Boss menu and payday. Every request is checked against the caller's own job and rank.

local C = ASXSocietyConfig
local wages = {} -- "job:grade" -> wage set by a boss (overrides the config)

local function trusted()
    local invoker = type(GetInvokingResource) == "function" and GetInvokingResource() or nil
    if invoker == nil or invoker == GetCurrentResourceName() or invoker:sub(1, 4) == "asx-" then
        return true
    end
    for _, name in ipairs(ASXConfig.trustedResources or {}) do
        if name == invoker then
            return true
        end
    end
    return false
end

local function db(fn, ...)
    local ok, a = pcall(fn, ...)
    if not ok then
        local msg = tostring(a)
        if msg:find("CreateThread", 1, true) or msg:find("DB calls per tick", 1, true) then
            return nil, "busy"
        end
        print(("[asx-society] database error: %s"):format(msg))
        return nil, "failed"
    end
    return a
end

local function gradeDef(job, grade)
    local def = ASXConfig.jobs[job]
    return def and def.grades and def.grades[grade] or nil
end

local function wage(job, grade)
    local w = wages[job .. ":" .. tostring(grade)]
    if w then
        return w
    end
    local g = gradeDef(job, grade)
    return g and g.salary or 0
end

local function storageId(job)
    return "society:" .. job
end

--- The caller's company and rank when they are its boss.
local function bossOf(src)
    local xPlayer = ASX.GetPlayerFromId(src)
    local job = xPlayer and xPlayer.getJob()
    if type(job) ~= "table" or not job.is_boss or job.name == C.benefitJob then
        return nil
    end
    return xPlayer, job
end

local function ranks(job)
    local out = {}
    for grade, g in pairs(ASXConfig.jobs[job].grades) do
        out[#out + 1] = { grade = grade, label = g.label, wage = wage(job, grade), boss = g.isBoss == true }
    end
    table.sort(out, function(a, b) return a.grade < b.grade end)
    return out
end

local function staff(job)
    local rows = db(MySQL.query.await,
        "SELECT citizenid, firstname, lastname, job_grade FROM asx_characters WHERE job = ? ORDER BY job_grade DESC, lastname LIMIT 200", { job })
    if rows == nil then
        return nil
    end
    local out = {}
    for i, r in ipairs(rows) do
        local src = nil
        for _, d in ipairs(ASX.core("GetPlayers") or {}) do
            if d.citizenid == r.citizenid then
                src = d
                break
            end
        end
        out[i] = {
            citizenid = r.citizenid, name = r.firstname .. " " .. r.lastname, grade = r.job_grade,
            online = src ~= nil, onduty = src ~= nil and src.job and src.job.onduty == true,
        }
    end
    return out
end

local function menu(src)
    local xPlayer, job = bossOf(src)
    if xPlayer == nil then
        return { ok = false, error = "only the boss can open this" }
    end
    local list = staff(job.name)
    if list == nil then
        return { ok = false, error = "busy" }
    end
    return {
        ok = true,
        company = { name = job.name, label = job.label, balance = ASX.core("GetSocietyMoney", job.name) or 0 },
        me = { citizenid = xPlayer.citizenid, grade = job.grade },
        ranks = ranks(job.name),
        staff = list,
        history = ASX.core("GetLedger", job.name, 12) or {},
        paydayMinutes = C.paydayMinutes,
        maxWage = C.maxWage,
    }
end

local function close(a, b)
    local ax, ay, az = GetPlayerCoords(a)
    local bx, by, bz = GetPlayerCoords(b)
    if not (tonumber(ax) and tonumber(bx)) then
        return false
    end
    local dx, dy, dz = ax - bx, ay - by, az - bz
    return dx * dx + dy * dy + dz * dz <= C.hireReach * C.hireReach
end

-- Actions -----------------------------------------------------------------------------------------

local function hire(src, target, grade)
    local xPlayer, job = bossOf(src)
    local other = ASX.GetPlayerFromId(tonumber(target) or -1)
    grade = math.tointeger(tonumber(grade))
    if xPlayer == nil then
        return false, "only the boss can do that"
    end
    if other == nil then
        return false, "that person is not here"
    end
    if other.citizenid == xPlayer.citizenid then
        return false, "you already work here"
    end
    if grade == nil or gradeDef(job.name, grade) == nil or grade >= job.grade then
        return false, "pick a rank below your own"
    end
    local theirs = other.getJob()
    if type(theirs) == "table" and theirs.name == job.name then
        return false, "they already work here"
    end
    if not close(src, other.source) then
        return false, "you need to be next to them"
    end
    local ok, err = ASX.core("SetJob", other.source, job.name, grade)
    if ok then
        TriggerClientEvent("asx:society:notice", other.source, ("You now work for %s as %s."):format(job.label, gradeDef(job.name, grade).label))
    end
    return ok, err
end

--- Changes the rank of an employee, or fires them (grade = nil).
local function setRank(src, citizenid, grade)
    local xPlayer, job = bossOf(src)
    if xPlayer == nil then
        return false, "only the boss can do that"
    end
    if type(citizenid) ~= "string" or citizenid == xPlayer.citizenid then
        return false, "you cannot change your own rank"
    end
    local row = db(MySQL.single.await, "SELECT job, job_grade FROM asx_characters WHERE citizenid = ?", { citizenid })
    if row == nil or row.job ~= job.name then
        return false, "they do not work here"
    end
    if row.job_grade >= job.grade then
        return false, "you cannot change someone of your rank or higher"
    end
    local newJob, newGrade = C.benefitJob, 0
    if grade ~= nil then
        grade = math.tointeger(tonumber(grade))
        if grade == nil or gradeDef(job.name, grade) == nil or grade >= job.grade then
            return false, "pick a rank below your own"
        end
        newJob, newGrade = job.name, grade
    end
    local ok, err = ASX.core("SetJobByCitizenId", citizenid, newJob, newGrade)
    local other = ok and ASX.GetPlayerFromCitizenId(citizenid)
    if other then
        TriggerClientEvent("asx:society:notice", other.source, grade == nil and ("You no longer work for %s."):format(job.label)
            or ("Your rank at %s is now %s."):format(job.label, gradeDef(job.name, grade).label))
    end
    return ok, err
end

local function setWage(src, grade, amount)
    local xPlayer, job = bossOf(src)
    grade = math.tointeger(tonumber(grade))
    local n = math.tointeger(tonumber(amount))
    if xPlayer == nil then
        return false, "only the boss can do that"
    end
    if grade == nil or gradeDef(job.name, grade) == nil then
        return false, "unknown rank"
    end
    if n == nil or n < 0 or n > C.maxWage then
        return false, ("wages go from $0 to $%d"):format(C.maxWage)
    end
    local ok, err = db(MySQL.query.await,
        "INSERT INTO asx_society_wages (job_name, grade, wage, updated_at) VALUES (?, ?, ?, ?) ON DUPLICATE KEY UPDATE wage = VALUES(wage), updated_at = VALUES(updated_at)",
        { job.name, grade, n, os.time() })
    if ok == nil then
        return false, err
    end
    wages[job.name .. ":" .. grade] = n
    return true
end

local function openStorage(src)
    local xPlayer, job = bossOf(src)
    if xPlayer == nil then
        return false, "only the boss can do that"
    end
    local r = exports["asx-inventory"]:RegisterContainer(storageId(job.name), "society", job.label .. " storage", C.storage.slots, C.storage.weight)
    if type(r) ~= "table" or not r.ok then
        return false, type(r) == "table" and r.error or "storage unavailable"
    end
    r = exports["asx-inventory"]:OpenContainer(src, storageId(job.name))
    return type(r) == "table" and r.ok, type(r) == "table" and r.error or nil
end

-- Payday -------------------------------------------------------------------------------------------

--- Pays every loaded worker on duty from their company, one per tick (each payment is a
--- transaction in asx-core and shares its per-tick database budget).
local function payday()
    local paid = 0
    for _, d in ipairs(ASX.core("GetPlayers") or {}) do
        local job = d.job
        if type(job) == "table" then
            local amount = wage(job.name, job.grade)
            if amount > 0 and job.name == C.benefitJob then
                if ASX.core("AddMoney", d.source, "bank", amount, "Unemployment benefit") then
                    paid = paid + 1
                end
            elseif amount > 0 and job.onduty then
                local ok, err = ASX.core("SocietyWithdraw", d.source, job.name, "bank", amount, "Wage · " .. job.label)
                if ok then
                    paid = paid + 1
                    TriggerClientEvent("asx:society:notice", d.source, ("Payday: $%d from %s."):format(amount, job.label))
                elseif err == "insufficient funds" then
                    TriggerClientEvent("asx:society:notice", d.source, ("%s could not pay your wage."):format(job.label))
                end
            end
            Wait(0)
        end
    end
    return paid
end

CreateThread(function()
    db(MySQL.query.await, [[CREATE TABLE IF NOT EXISTS asx_society_wages (
        job_name VARCHAR(32) NOT NULL,
        grade INT NOT NULL,
        wage INT NOT NULL CHECK (wage >= 0 AND wage <= 1000000),
        updated_at INT NOT NULL,
        PRIMARY KEY (job_name, grade)
    )]])
    Wait(0)
    for _, r in ipairs(db(MySQL.query.await, "SELECT job_name, grade, wage FROM asx_society_wages") or {}) do
        wages[r.job_name .. ":" .. r.grade] = r.wage
    end
    while true do
        Wait(math.max(1, C.paydayMinutes) * 60000)
        payday()
    end
end)

-- Network ------------------------------------------------------------------------------------------

local function act(name, fn)
    lib.callback.register(name, function(src, ...)
        if not lib.throttle("asx:society", src, 8, 3) then
            return { ok = false, error = "slow down" }
        end
        local ok, err = fn(src, ...)
        local res = menu(src)
        if not ok then
            res.ok, res.error = false, err == "insufficient funds" and "not enough money" or (err or "failed")
        end
        return res
    end)
end

lib.callback.register("asx:society:open", function(src)
    if not lib.throttle("asx:society", src, 8, 3) then
        return { ok = false, error = "slow down" }
    end
    return menu(src)
end)
act("asx:society:hire", hire)
act("asx:society:rank", function(src, citizenid, grade) return setRank(src, citizenid, grade) end)
act("asx:society:fire", function(src, citizenid) return setRank(src, citizenid, nil) end)
act("asx:society:wage", setWage)
act("asx:society:storage", openStorage)

--- Company storage for staff on duty, at their stash point. Closes when they walk away.
lib.callback.register("asx:society:stash", function(src, job)
    if not lib.throttle("asx:society", src, 8, 3) then
        return { ok = false, error = "slow down" }
    end
    local spot = type(job) == "string" and C.stashes[job] or nil
    local xPlayer = ASX.GetPlayerFromId(src)
    local j = xPlayer and xPlayer.getJob()
    if spot == nil or type(j) ~= "table" or j.name ~= job or not j.onduty then
        return { ok = false, error = "for staff on duty only" }
    end
    local x, y, z = GetPlayerCoords(src)
    local reach = spot.reach + 2.0
    if not tonumber(x) or (x - spot.x) ^ 2 + (y - spot.y) ^ 2 + (z - spot.z) ^ 2 > reach * reach then
        return { ok = false, error = "you are too far away" }
    end
    local r = exports["asx-inventory"]:RegisterContainer(storageId(job), "society", (j.label or job) .. " storage", C.storage.slots, C.storage.weight)
    if type(r) ~= "table" or not r.ok then
        return { ok = false, error = type(r) == "table" and r.error or "storage unavailable" }
    end
    r = exports["asx-inventory"]:OpenContainer(src, storageId(job), spot)
    return { ok = type(r) == "table" and r.ok == true, error = type(r) == "table" and r.error or nil }
end)

exports("RunPayday", function()
    if not trusted() then
        return false
    end
    CreateThread(payday)
    return true
end)

exports("GetWage", function(job, grade)
    return type(job) == "string" and wage(job, math.tointeger(tonumber(grade)) or 0) or 0
end)
