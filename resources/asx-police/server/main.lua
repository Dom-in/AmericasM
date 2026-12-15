-- Police: cuffs, escort, search, fines, jail, dispatch and the MDT. Every action names no target:
-- the server picks the nearest player within reach, so a client cannot act on someone far away.

local C = ASXPoliceConfig
local cuffed = {}    -- [src] = officer src
local escorts = {}   -- [officer] = src being escorted
local jailed = {}    -- [src] = unix time the jail time ends
local lastCall = {}  -- [src] = os.time() of their last dispatch call
local recent = {}    -- the last few dispatch calls, newest last
local seated = {}    -- [src] = netId of the car a cuffed person was put in
local lastShot = {}  -- [src] = os.time() of the last shots-fired alert about them
local callId = 0

local function db(fn, ...)
    local ok, a, b = pcall(fn, ...)
    if not ok then
        local msg = tostring(a)
        if msg:find("CreateThread", 1, true) or msg:find("DB calls per tick", 1, true) then
            return nil, "busy"
        end
        print(("[asx-police] database error: %s"):format(msg))
        return nil, "failed"
    end
    return a, b
end

local function fail(text)
    return { ok = false, error = text }
end

--- The player object of an on-duty officer, or nil and why not.
local function officer(src)
    local p = ASX.GetPlayerFromId(src)
    if p == nil then
        return nil, "no character loaded"
    end
    local job = p.getJob()
    if type(job) ~= "table" or not C.jobs[job.name] then
        return nil, "only the police can do that"
    end
    if not job.onduty then
        return nil, "go on duty first"
    end
    return p
end

local function onDuty(src)
    return (officer(src)) ~= nil
end

local function distance2(a, b)
    local ax, ay, az = GetPlayerCoords(a)
    local bx, by, bz = GetPlayerCoords(b)
    if not (tonumber(ax) and tonumber(bx)) then
        return math.huge
    end
    return (ax - bx) ^ 2 + (ay - by) ^ 2 + (az - bz) ^ 2
end

--- The nearest other loaded player in the same world within reach.
local function nearest(src)
    local best, bestD = nil, C.reach * C.reach
    local bucket = GetPlayerRoutingBucket(src)
    for _, raw in ipairs(GetPlayers()) do
        local id = tonumber(raw)
        if id and id ~= src and ASX.GetPlayerFromId(id) ~= nil and GetPlayerRoutingBucket(id) == bucket then
            local d = distance2(src, id)
            if d <= bestD then
                best, bestD = id, d
            end
        end
    end
    return best
end

--- Runs an officer action on the nearest player: fn(cop, target) returns the reply.
local function act(name, fn)
    lib.callback.register(name, function(src, ...)
        if not lib.throttle("asx:police", src, 6, 2) then
            return fail("slow down")
        end
        local cop, why = officer(src)
        if cop == nil then
            return fail(why)
        end
        local target = nearest(src)
        if target == nil then
            return fail("nobody close enough")
        end
        return fn(cop, target, ...)
    end)
end

local function nameOf(src)
    local p = ASX.GetPlayerFromId(src)
    return p and p.getName() or ("#" .. tostring(src))
end

local function isDowned(src)
    local ok, v = pcall(function() return exports["americasm-death-respawn"]:IsDowned(src) end)
    return ok and v == true
end

-- Cuffs and escort -------------------------------------------------------------------------------

local function setCuffed(src, by)
    cuffed[src] = by
    pcall(SetStateBag, "player:" .. src, "asx:cuffed", by ~= nil, true)
    TriggerClientEvent("asx:police:cuffed", src, by ~= nil)
    if by == nil then
        for cop, who in pairs(escorts) do
            if who == src then
                escorts[cop] = nil
            end
        end
    end
end

act("asx:police:cuff", function(cop, target)
    if cuffed[target] then
        setCuffed(target, nil)
        return { ok = true, cuffed = false, name = nameOf(target) }
    end
    setCuffed(target, cop.source)
    return { ok = true, cuffed = true, name = nameOf(target) }
end)

act("asx:police:escort", function(cop, target)
    if escorts[cop.source] then
        escorts[cop.source] = nil
        return { ok = true, escorting = false }
    end
    if not cuffed[target] then
        return fail("cuff them first")
    end
    escorts[cop.source] = target
    return { ok = true, escorting = true, name = nameOf(target) }
end)

-- The escorted person is kept a step behind the officer.
CreateThread(function()
    while true do
        Wait(next(escorts) and 400 or 1500)
        for cop, who in pairs(escorts) do
            local x, y, z = GetPlayerCoords(cop)
            if not cuffed[who] or ASX.GetPlayerFromId(cop) == nil or not tonumber(x) then
                escorts[cop] = nil
            elseif distance2(cop, who) > 1.8 * 1.8 then
                local h = math.rad(type(GetPlayerHeading) == "function" and tonumber(GetPlayerHeading(cop)) or 0)
                pcall(SetPlayerCoords, who, x + math.sin(h) * 0.9, y - math.cos(h) * 0.9, z)
            end
        end
    end
end)

act("asx:police:search", function(cop, target)
    if not cuffed[target] and not isDowned(target) then
        return fail("they must be cuffed or down")
    end
    local ok, r = pcall(function() return exports["asx-inventory"]:OpenPockets(cop.source, target, C.reach + 0.5) end)
    if not ok or type(r) ~= "table" or not r.ok then
        return fail(ok and type(r) == "table" and r.error or "try again")
    end
    return { ok = true, name = nameOf(target) }
end)

-- Fines and jail ---------------------------------------------------------------------------------

act("asx:police:fine", function(cop, target, amount, reason)
    local n = math.tointeger(tonumber(amount))
    if n == nil or n < 1 or n > C.maxFine then
        return fail("fines are $1 to $" .. C.maxFine)
    end
    if type(reason) ~= "string" or #reason:gsub("%s", "") < 2 then
        return fail("add a reason")
    end
    local ok, r = pcall(function()
        return exports["asx-billing"]:SendBill(cop.source, target, n, "Fine: " .. reason:sub(1, 80), true)
    end)
    if not ok or type(r) ~= "table" or not r.ok then
        return fail(ok and type(r) == "table" and r.error or "try again")
    end
    return { ok = true, name = nameOf(target), amount = n }
end)

local function toCell(src)
    pcall(SetPlayerCoords, src, C.jail.x, C.jail.y, C.jail.z)
end

local function release(src)
    jailed[src] = nil
    ASX.core("SetMetadata", src, "jailed", 0)
    pcall(SetPlayerCoords, src, C.release.x, C.release.y, C.release.z)
    TriggerClientEvent("asx:police:jail", src, 0)
end

act("asx:police:jail", function(cop, target, minutes)
    local m = math.tointeger(tonumber(minutes))
    if m == nil or m < 1 or m > C.maxJailMinutes then
        return fail("jail time is 1 to " .. C.maxJailMinutes .. " minutes")
    end
    if not cuffed[target] then
        return fail("cuff them first")
    end
    local untilAt = os.time() + m * 60
    local ok, err = ASX.core("SetMetadata", target, "jailed", untilAt)
    if not ok then
        return fail(err == "busy" and "busy" or "try again")
    end
    setCuffed(target, nil)
    jailed[target] = untilAt
    toCell(target)
    TriggerClientEvent("asx:police:jail", target, untilAt - os.time())
    return { ok = true, name = nameOf(target), minutes = m }
end)

lib.callback.register("asx:police:unjail", function(src, citizenid)
    local cop, why = officer(src)
    if cop == nil then
        return fail(why)
    end
    local p = type(citizenid) == "string" and ASX.GetPlayerFromCitizenId(citizenid) or nil
    if p == nil or not jailed[p.source] then
        return fail("they are not in jail")
    end
    release(p.source)
    return { ok = true }
end)

-- Keeps the jailed in the cell and lets them out when the time is up.
CreateThread(function()
    while true do
        Wait(5000)
        local now = os.time()
        for src, untilAt in pairs(jailed) do
            if ASX.GetPlayerFromId(src) == nil then
                jailed[src] = nil
            elseif untilAt <= now then
                release(src)
            else
                local x, y, z = GetPlayerCoords(src)
                local r = C.jail.radius
                if tonumber(x) and (x - C.jail.x) ^ 2 + (y - C.jail.y) ^ 2 + (z - C.jail.z) ^ 2 > r * r then
                    toCell(src)
                end
            end
        end
    end
end)

-- Seat in a car (engine task T-017) ----------------------------------------------------------------
-- Needs the engine's SetPedIntoVehicle (and TaskLeaveVehicle to take them out). Until a server
-- has it, these say so instead of failing.

local function engineArgs(src, netId)
    local getPed, fromNet = ASX.native("GetPlayerPed"), ASX.native("NetworkGetEntityFromNetworkId")
    return getPed and getPed(src) or src, fromNet and fromNet(netId) or netId
end

local function nearestCar(cop)
    local ok, car = pcall(function() return exports["asx-vehicles"]:NearestSpawned(cop, C.seatReach) end)
    return ok and type(car) == "table" and car.netId and car or nil
end

act("asx:police:seat", function(cop, target)
    local seat = ASX.native("SetPedIntoVehicle")
    if seat == nil then
        return fail("putting people in cars is not available on this server yet")
    end
    if not cuffed[target] then
        return fail("cuff them first")
    end
    local car = nearestCar(cop.source)
    if car == nil then
        return fail("no car close enough")
    end
    local ped, veh = engineArgs(target, car.netId)
    for _, s in ipairs(C.prisonerSeats) do
        local ok, r = pcall(seat, ped, veh, s)
        if ok and r ~= false then
            for c, who in pairs(escorts) do
                if who == target then
                    escorts[c] = nil
                end
            end
            seated[target] = car.netId
            return { ok = true, name = nameOf(target), plate = car.plate }
        end
    end
    return fail("no free seat in that car")
end)

act("asx:police:unseat", function(cop, target)
    -- The person in the car may be further than arm's length: take the nearest seated one.
    local leave = ASX.native("TaskLeaveVehicle")
    if leave == nil then
        return fail("taking people out of cars is not available on this server yet")
    end
    local car = nearestCar(cop.source)
    local who = nil
    for src, netId in pairs(seated) do
        if car and netId == car.netId then
            who = src
        end
    end
    if who == nil then
        return fail("nobody is held in that car")
    end
    local ped, veh = engineArgs(who, car.netId)
    if not pcall(leave, ped, veh, 16) then
        return fail("try again")
    end
    seated[who] = nil
    return { ok = true, name = nameOf(who) }
end)

-- Dispatch ---------------------------------------------------------------------------------------

local function alert(kind, x, y, z, text, from)
    if not (tonumber(x) and tonumber(y) and tonumber(z)) then
        return 0
    end
    callId = callId + 1
    local call = {
        id = callId, kind = tostring(kind):sub(1, 16), text = tostring(text or ""):sub(1, 140),
        x = x, y = y, z = z, from = from, pin = C.pinSeconds,
    }
    recent[#recent + 1] = { id = call.id, kind = call.kind, text = call.text, x = x, y = y, z = z, at = os.time() }
    if #recent > 10 then
        table.remove(recent, 1)
    end
    local sent = 0
    for _, raw in ipairs(GetPlayers()) do
        local id = tonumber(raw)
        if id and onDuty(id) then
            TriggerClientEvent("asx:police:dispatch", id, call)
            sent = sent + 1
        end
    end
    return sent
end

--- A call from a player: anyone may call 911; on-duty officers may call for backup.
lib.callback.register("asx:police:call", function(src, kind, text)
    if ASX.GetPlayerFromId(src) == nil then
        return fail("no character loaded")
    end
    if kind ~= "911" and kind ~= "backup" then
        return fail("unknown call")
    end
    if kind == "backup" and not onDuty(src) then
        return fail("only on-duty police can call for backup")
    end
    local now = os.time()
    if kind == "911" then
        if lastCall[src] and now - lastCall[src] < C.callCooldownSeconds then
            return fail("wait a moment before calling again")
        end
        if type(text) ~= "string" or #text:gsub("%s", "") < 3 then
            return fail("say what happened")
        end
    end
    lastCall[src] = now
    local x, y, z = GetPlayerCoords(src)
    local sent = alert(kind, x, y, z, kind == "backup" and ("Officer " .. nameOf(src) .. " needs backup") or text, nameOf(src))
    return { ok = true, officers = sent }
end)

exports("RecentCalls", function()
    return recent
end)

exports("Alert", function(kind, x, y, z, text)
    return alert(kind, tonumber(x), tonumber(y), tonumber(z), text, nil)
end)

-- Shots fired (engine task T-016): a call to on-duty officers, at most once per shooter per
-- shotsCooldownSeconds. Officers on duty set none off.
ASX.onShot(function(shot)
    if onDuty(shot.src) or ASX.GetPlayerFromId(shot.src) == nil then
        return
    end
    local now = os.time()
    if lastShot[shot.src] and now - lastShot[shot.src] < C.shotsCooldownSeconds then
        return
    end
    local x, y, z = shot.x, shot.y, shot.z
    if not (x and y and z) then
        x, y, z = GetPlayerCoords(shot.src)
    end
    lastShot[shot.src] = now
    alert("shots", x, y, z, "Shots fired", nil)
end)

-- MDT --------------------------------------------------------------------------------------------

local function mdt(name, fn)
    lib.callback.register(name, function(src, ...)
        if not lib.throttle("asx:police:mdt", src, 8, 2) then
            return fail("slow down")
        end
        local cop, why = officer(src)
        if cop == nil then
            return fail(why)
        end
        return fn(cop, ...)
    end)
end

local function cleanText(s, max)
    if type(s) ~= "string" then
        return nil
    end
    s = s:gsub("[%c]", " "):gsub("^%s+", ""):gsub("%s+$", "")
    if #s < 2 then
        return nil
    end
    return s:sub(1, max)
end

mdt("asx:police:mdt:search", function(_, query)
    -- Names and citizen ids only: letters, digits, spaces, hyphens and apostrophes.
    if type(query) ~= "string" then
        return fail("type a name or citizen id")
    end
    query = query:gsub("[^%w%s'%-]", ""):gsub("^%s+", ""):gsub("%s+$", "")
    if #query < 2 then
        return fail("type at least 2 letters")
    end
    local words = {}
    for w in query:gmatch("%S+") do
        words[#words + 1] = w
    end
    local first, last = nil, nil
    if #words == 2 then
        first, last = words[1], words[2]
    end
    local rows, err
    if first then
        rows, err = db(MySQL.query.await, [[
            SELECT citizenid, firstname, lastname, dob, job,
                   (SELECT COUNT(*) FROM asx_warrants w WHERE w.citizenid = c.citizenid AND w.active = 1) AS warrants
            FROM asx_characters c WHERE firstname LIKE ? AND lastname LIKE ? ORDER BY lastname, firstname LIMIT ]] .. C.mdtResults,
            { first .. "%", last .. "%" })
    else
        rows, err = db(MySQL.query.await, [[
            SELECT citizenid, firstname, lastname, dob, job,
                   (SELECT COUNT(*) FROM asx_warrants w WHERE w.citizenid = c.citizenid AND w.active = 1) AS warrants
            FROM asx_characters c WHERE citizenid = ? OR firstname LIKE ? OR lastname LIKE ? ORDER BY lastname, firstname LIMIT ]] .. C.mdtResults,
            { query:upper(), query .. "%", query .. "%" })
    end
    if rows == nil then
        return fail(err or "failed")
    end
    local out = {}
    for _, r in ipairs(rows) do
        out[#out + 1] = { citizenid = r.citizenid, name = r.firstname .. " " .. r.lastname, dob = r.dob, job = r.job, warrants = math.tointeger(r.warrants) or 0 }
    end
    return { ok = true, people = out }
end)

mdt("asx:police:mdt:person", function(_, citizenid)
    if type(citizenid) ~= "string" or not citizenid:match("^[%u%d]+$") or #citizenid > 12 then
        return fail("no such person")
    end
    local p, err = db(MySQL.single.await, "SELECT citizenid, firstname, lastname, dob, sex, height, job, phone FROM asx_characters WHERE citizenid = ?", { citizenid })
    if p == nil then
        return fail(err or "no such person")
    end
    local warrants = db(MySQL.query.await, "SELECT id, reason, created_at FROM asx_warrants WHERE citizenid = ? AND active = 1 ORDER BY id DESC LIMIT 20", { citizenid }) or {}
    local cars = db(MySQL.query.await, "SELECT plate, model, state FROM asx_vehicles WHERE citizenid = ? ORDER BY plate LIMIT 20", { citizenid }) or {}
    local reports = db(MySQL.query.await, "SELECT id, title, created_at FROM asx_police_reports WHERE subject = ? ORDER BY id DESC LIMIT 20", { citizenid }) or {}
    local online = ASX.GetPlayerFromCitizenId(citizenid)
    return {
        ok = true,
        person = {
            citizenid = p.citizenid, name = p.firstname .. " " .. p.lastname, dob = p.dob, sex = p.sex,
            height = math.tointeger(p.height), job = p.job, phone = p.phone,
            jailedUntil = online and jailed[online.source] or 0,
        },
        warrants = warrants, vehicles = cars, reports = reports,
    }
end)

mdt("asx:police:mdt:plate", function(_, plate)
    if type(plate) ~= "string" then
        return fail("type a plate")
    end
    plate = plate:upper():gsub("[^%u%d]", "")
    if #plate < 2 or #plate > 8 then
        return fail("type a plate")
    end
    local v, err = db(MySQL.single.await, [[
        SELECT v.plate, v.model, v.state, c.citizenid, c.firstname, c.lastname,
               (SELECT COUNT(*) FROM asx_warrants w WHERE w.citizenid = c.citizenid AND w.active = 1) AS warrants
        FROM asx_vehicles v JOIN asx_characters c ON c.citizenid = v.citizenid WHERE v.plate = ?]], { plate })
    if v == nil then
        return fail(err == "busy" and "busy" or "no car with that plate")
    end
    return { ok = true, vehicle = {
        plate = v.plate, model = v.model, state = v.state, owner = v.firstname .. " " .. v.lastname,
        citizenid = v.citizenid, warrants = math.tointeger(v.warrants) or 0,
    } }
end)

mdt("asx:police:mdt:warrant", function(cop, citizenid, reason)
    reason = cleanText(reason, 160)
    if reason == nil then
        return fail("add a reason")
    end
    if type(citizenid) ~= "string" or not citizenid:match("^[%u%d]+$") or #citizenid > 12 then
        return fail("no such person")
    end
    local id, err = db(MySQL.insert.await,
        "INSERT INTO asx_warrants (citizenid, reason, issued_by, active, created_at) SELECT citizenid, ?, ?, 1, ? FROM asx_characters WHERE citizenid = ?",
        { reason, cop.citizenid, os.time(), citizenid })
    if not id or id == 0 then
        return fail(err or "no such person")
    end
    return { ok = true, id = id }
end)

mdt("asx:police:mdt:clear", function(_, id)
    id = math.tointeger(tonumber(id))
    if id == nil then
        return fail("no such warrant")
    end
    local n, err = db(MySQL.update.await, "UPDATE asx_warrants SET active = 0, cleared_at = ? WHERE id = ? AND active = 1", { os.time(), id })
    if not n or n == 0 then
        return fail(err or "no such warrant")
    end
    return { ok = true }
end)

mdt("asx:police:mdt:report", function(cop, title, body, subject)
    title, body = cleanText(title, 96), cleanText(body, 2000)
    if title == nil or body == nil then
        return fail("add a title and what happened")
    end
    if subject ~= nil and (type(subject) ~= "string" or not subject:match("^[%u%d]+$") or #subject > 12) then
        return fail("no such person")
    end
    local id, err = db(MySQL.insert.await,
        "INSERT INTO asx_police_reports (title, body, author, subject, created_at) VALUES (?, ?, ?, ?, ?)",
        { title, body, cop.citizenid, subject, os.time() })
    if not id then
        return fail(err or "failed")
    end
    return { ok = true, id = id }
end)

mdt("asx:police:mdt:reports", function()
    local rows, err = db(MySQL.query.await, [[
        SELECT r.id, r.title, r.created_at, a.firstname AS a_first, a.lastname AS a_last, s.firstname AS s_first, s.lastname AS s_last
        FROM asx_police_reports r
        LEFT JOIN asx_characters a ON a.citizenid = r.author
        LEFT JOIN asx_characters s ON s.citizenid = r.subject
        ORDER BY r.id DESC LIMIT 20]])
    if rows == nil then
        return fail(err or "failed")
    end
    local out = {}
    for _, r in ipairs(rows) do
        out[#out + 1] = {
            id = r.id, title = r.title, at = r.created_at,
            author = r.a_first and (r.a_first .. " " .. r.a_last) or "",
            subject = r.s_first and (r.s_first .. " " .. r.s_last) or "",
        }
    end
    return { ok = true, reports = out }
end)

mdt("asx:police:mdt:read", function(_, id)
    id = math.tointeger(tonumber(id))
    local r = id and db(MySQL.single.await, "SELECT id, title, body, created_at FROM asx_police_reports WHERE id = ?", { id }) or nil
    if r == nil then
        return fail("no such report")
    end
    return { ok = true, report = r }
end)

lib.callback.register("asx:police:mdt:open", function(src)
    local cop, why = officer(src)
    if cop == nil then
        return fail(why)
    end
    return { ok = true, officer = cop.getName() }
end)

-- Lifecycle --------------------------------------------------------------------------------------

AddEventHandler("asx:playerLoaded", function(src, snap)
    src = tonumber(src)
    local untilAt = type(snap) == "table" and type(snap.metadata) == "table" and tonumber(snap.metadata.jailed) or 0
    if src and untilAt and untilAt > os.time() then
        jailed[src] = untilAt
        toCell(src)
        TriggerClientEvent("asx:police:jail", src, untilAt - os.time())
    end
end)

local function forget(src)
    if src == nil then
        return
    end
    cuffed[src], escorts[src], jailed[src], lastCall[src] = nil, nil, nil, nil
    seated[src], lastShot[src] = nil, nil
    for cop, who in pairs(escorts) do
        if who == src then
            escorts[cop] = nil
        end
    end
    -- Cuffs put on by an officer who leaves stay on; anyone on duty can take them off.
end

AddEventHandler("asx:playerLogout", function(src)
    forget(tonumber(src))
end)

AddEventHandler("playerDropped", function()
    forget(tonumber(source))
end)

exports("IsCuffed", function(src)
    return cuffed[tonumber(src)] ~= nil
end)

exports("JailedUntil", function(src)
    return jailed[tonumber(src)] or 0
end)
