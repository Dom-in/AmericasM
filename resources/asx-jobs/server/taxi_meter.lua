-- Server-authoritative taxi meter: computes fare from ASXJobsConfig.routes.taxi rates,
-- broadcasts live state to the driver and seated passengers, enforces driver-only controls,
-- and bills the passenger via asx-billing when stopped.

local C = ASXJobsConfig
local M = C.taxiMeter or {}

local meters = {}        -- driverSrc -> meter state
local vehicleMeters = {} -- vehicleNetId -> driverSrc
local passengerOf = {}   -- passengerSrc -> driverSrc
local playerVehicle = {} -- src -> { netId = int, seat = int, driver = int? }

local function nowMs()
    if type(GetGameTimer) == "function" then
        return GetGameTimer()
    end
    return math.floor(os.clock() * 1000)
end

local function meterRates()
    local taxi = (C.routes and C.routes.taxi) or {}
    return {
        baseFare = tonumber(M.baseFare) or tonumber(taxi.pay) or 40,
        perMetre = tonumber(M.perMetre) or tonumber(taxi.perMetre) or 2.0,
        perSecond = tonumber(M.perSecond) or 0.5,
        maxFare = tonumber(M.maxFare) or 50000,
    }
end

--- Computes the integer fare from distance (metres) and running elapsed time (seconds).
local function computeFare(distance, elapsed, rates)
    rates = rates or meterRates()
    local d = math.max(0, tonumber(distance) or 0)
    local t = math.max(0, tonumber(elapsed) or 0)
    local raw = math.floor(rates.baseFare + d * rates.perMetre + t * rates.perSecond + 0.0001)
    return math.max(0, math.min(rates.maxFare, raw))
end

local function isOnDutyTaxi(src)
    local p = ASX.GetPlayerFromId(src)
    local j = p and p.getJob()
    return type(j) == "table" and j.name == (M.job or "taxi") and j.onduty == true
end

local function validNetId(raw)
    local n = math.tointeger(tonumber(raw))
    if n == nil or n <= 0 then
        return nil
    end
    return n
end

local function distanceBetween(a, b)
    if GetPlayerRoutingBucket(a) ~= GetPlayerRoutingBucket(b) then
        return math.huge
    end
    local ax, ay, az = GetPlayerCoords(a)
    local bx, by, bz = GetPlayerCoords(b)
    if not (tonumber(ax) and tonumber(bx)) then
        return math.huge
    end
    local dx, dy, dz = ax - bx, ay - by, az - bz
    return math.sqrt(dx * dx + dy * dy + dz * dz)
end

local function passengerCount(m)
    local n = 0
    for _ in pairs(m.passengers) do
        n = n + 1
    end
    return n
end

local function round1(v)
    return math.floor((tonumber(v) or 0) * 10 + 0.5) / 10
end

local function snapshot(m, isDriver)
    return {
        driver = m.driver,
        driverName = m.driverName,
        status = m.status,
        fare = m.fare,
        distance = round1(m.distance),
        elapsed = round1(m.elapsed),
        baseFare = m.rates.baseFare,
        perMetre = m.rates.perMetre,
        perSecond = m.rates.perSecond,
        passengers = passengerCount(m),
        isDriver = isDriver == true,
    }
end

--- Advances a running meter by elapsed time and driver movement. Paused meters never accumulate.
local function sampleMeter(m)
    if m == nil or m.status ~= "running" then
        return
    end
    local now = nowMs()
    local prev = m.lastMs or now
    local dt = math.max(0, (now - prev) / 1000.0)
    local x, y, z = GetPlayerCoords(m.driver)
    if tonumber(x) then
        if tonumber(m.lastX) then
            local dx, dy, dz = x - m.lastX, y - m.lastY, z - m.lastZ
            local dist = math.sqrt(dx * dx + dy * dy + dz * dz)
            local minMove = tonumber(M.minMove) or 0.25
            local maxStepSpeed = tonumber(M.maxStepSpeed) or 55.0
            local maxDist = maxStepSpeed * math.max(dt, 0.25) + 4.0
            if dist >= minMove and dist <= maxDist then
                m.distance = m.distance + dist
            end
        end
        m.lastX, m.lastY, m.lastZ = x, y, z
    end
    m.elapsed = m.elapsed + dt
    m.lastMs = now
    m.fare = computeFare(m.distance, m.elapsed, m.rates)
end

local function detachPassenger(passSrc, notifyHide)
    local driverSrc = passengerOf[passSrc]
    if driverSrc then
        local m = meters[driverSrc]
        if m then
            m.passengers[passSrc] = nil
        end
        passengerOf[passSrc] = nil
    end
    if notifyHide then
        TriggerClientEvent("asx:jobs:taxi:meter:hide", passSrc)
    end
end

local function attachPassenger(m, passSrc)
    if m == nil or passSrc == nil or passSrc == m.driver then
        return false
    end
    if ASX.GetPlayerFromId(passSrc) == nil then
        return false
    end
    local prevDriver = passengerOf[passSrc]
    if prevDriver and prevDriver ~= m.driver then
        detachPassenger(passSrc, false)
    end
    m.passengers[passSrc] = true
    passengerOf[passSrc] = m.driver
    return true
end

local function broadcastMeter(m)
    if m == nil then
        return
    end
    TriggerClientEvent("asx:jobs:taxi:meter:sync", m.driver, snapshot(m, true))
    local passSnap = snapshot(m, false)
    for pid in pairs(m.passengers) do
        TriggerClientEvent("asx:jobs:taxi:meter:sync", pid, passSnap)
    end
end

local function syncSeatedPassengers(m)
    if m == nil then
        return
    end
    local reach = tonumber(M.passengerReach) or 6.0
    for pid, seatInfo in pairs(playerVehicle) do
        if pid ~= m.driver and seatInfo.seat >= 1 and ASX.GetPlayerFromId(pid) ~= nil then
            local sameCar = (m.vehicleNetId ~= nil and seatInfo.netId == m.vehicleNetId)
                or (seatInfo.driver ~= nil and seatInfo.driver == m.driver)
            if sameCar and distanceBetween(m.driver, pid) <= reach then
                attachPassenger(m, pid)
            end
        end
    end
end

local function prunePassengers(m)
    if m == nil then
        return
    end
    local maxDist = (tonumber(M.passengerReach) or 6.0) * 2.0
    local toDrop = {}
    for pid in pairs(m.passengers) do
        if ASX.GetPlayerFromId(pid) == nil or distanceBetween(m.driver, pid) > maxDist then
            toDrop[#toDrop + 1] = pid
        end
    end
    for _, pid in ipairs(toDrop) do
        detachPassenger(pid, true)
    end
end

local function clearMeter(driverSrc, notifyStopped, summary)
    local m = meters[driverSrc]
    if m == nil then
        return nil
    end
    local audience = {}
    for pid in pairs(m.passengers) do
        audience[#audience + 1] = pid
        passengerOf[pid] = nil
    end
    if m.vehicleNetId and vehicleMeters[m.vehicleNetId] == driverSrc then
        vehicleMeters[m.vehicleNetId] = nil
    end
    meters[driverSrc] = nil
    if notifyStopped then
        local payload = summary or { fare = m.fare, distance = round1(m.distance), elapsed = round1(m.elapsed), billed = false }
        TriggerClientEvent("asx:jobs:taxi:meter:stopped", driverSrc, payload)
        for _, pid in ipairs(audience) do
            TriggerClientEvent("asx:jobs:taxi:meter:stopped", pid, payload)
        end
    end
    return audience
end

local function isPassengerActor(src)
    if passengerOf[src] ~= nil then
        return true
    end
    local pv = playerVehicle[src]
    return pv ~= nil and pv.seat >= 1
end

local function ownedMeter(src)
    local m = meters[src]
    if m ~= nil then
        return m, nil
    end
    if isPassengerActor(src) then
        return nil, "only the driver can control the meter"
    end
    return nil, "no active meter"
end

local function pickBillPassenger(m, requestedTarget)
    local req = math.tointeger(tonumber(requestedTarget))
    if req and m.passengers[req] and ASX.GetPlayerFromId(req) ~= nil then
        return req
    end
    local bestPid, bestDist = nil, math.huge
    for pid in pairs(m.passengers) do
        if ASX.GetPlayerFromId(pid) ~= nil then
            local d = distanceBetween(m.driver, pid)
            if d < bestDist or (d == bestDist and (bestPid == nil or pid < bestPid)) then
                bestPid, bestDist = pid, d
            end
        end
    end
    return bestPid
end

local function formatLabel(distance, elapsed)
    local secs = math.floor(elapsed + 0.5)
    local mins = math.floor(secs / 60)
    local rem = secs % 60
    return ("Taxi fare (%.0f m, %d:%02d)"):format(distance, mins, rem)
end

-- Callbacks -------------------------------------------------------------------------------------

lib.callback.register("asx:jobs:taxi:meter:state", function(src)
    if not lib.throttle("asx:jobs:taxi:meter:state", src, 8, 2) then
        return { ok = false, error = "slow down" }
    end
    if ASX.GetPlayerFromId(src) == nil then
        return { ok = false, error = "no character loaded" }
    end
    local m = meters[src]
    if m then
        sampleMeter(m)
        return { ok = true, meter = snapshot(m, true), rates = m.rates, canDrive = isOnDutyTaxi(src) }
    end
    local drv = passengerOf[src]
    if drv and meters[drv] then
        sampleMeter(meters[drv])
        return { ok = true, meter = snapshot(meters[drv], false), rates = meters[drv].rates, canDrive = false }
    end
    return { ok = true, meter = nil, rates = meterRates(), canDrive = isOnDutyTaxi(src) }
end)

lib.callback.register("asx:jobs:taxi:meter:start", function(src, rawVehNetId)
    if not lib.throttle("asx:jobs:taxi:meter", src, 8, 2) then
        return { ok = false, error = "slow down" }
    end
    local xPlayer = ASX.GetPlayerFromId(src)
    if xPlayer == nil then
        return { ok = false, error = "no character loaded" }
    end
    if isPassengerActor(src) then
        return { ok = false, error = "only the driver can control the meter" }
    end
    if not isOnDutyTaxi(src) then
        return { ok = false, error = "go on duty first" }
    end
    local vehNetId = validNetId(rawVehNetId) or (playerVehicle[src] and playerVehicle[src].seat == 0 and playerVehicle[src].netId or nil)
    if vehNetId and vehicleMeters[vehNetId] ~= nil and vehicleMeters[vehNetId] ~= src then
        return { ok = false, error = "only the driver can control the meter" }
    end
    local existing = meters[src]
    if existing then
        if existing.status == "paused" then
            local x, y, z = GetPlayerCoords(src)
            existing.status = "running"
            existing.lastMs = nowMs()
            existing.lastX, existing.lastY, existing.lastZ = x, y, z
        else
            sampleMeter(existing)
        end
        if vehNetId and existing.vehicleNetId == nil then
            existing.vehicleNetId = vehNetId
            vehicleMeters[vehNetId] = src
        end
        syncSeatedPassengers(existing)
        broadcastMeter(existing)
        return { ok = true, meter = snapshot(existing, true) }
    end
    local rates = meterRates()
    local x, y, z = GetPlayerCoords(src)
    local m = {
        driver = src,
        driverCid = xPlayer.citizenid,
        driverName = xPlayer.getName(),
        vehicleNetId = vehNetId,
        status = "running",
        rates = rates,
        distance = 0.0,
        elapsed = 0.0,
        fare = computeFare(0, 0, rates),
        lastMs = nowMs(),
        lastX = x, lastY = y, lastZ = z,
        passengers = {},
    }
    meters[src] = m
    if vehNetId then
        vehicleMeters[vehNetId] = src
    end
    syncSeatedPassengers(m)
    broadcastMeter(m)
    return { ok = true, meter = snapshot(m, true) }
end)

lib.callback.register("asx:jobs:taxi:meter:pause", function(src)
    if not lib.throttle("asx:jobs:taxi:meter", src, 8, 2) then
        return { ok = false, error = "slow down" }
    end
    local m, err = ownedMeter(src)
    if m == nil then
        return { ok = false, error = err }
    end
    if m.status ~= "running" then
        return { ok = false, error = "meter is already paused" }
    end
    sampleMeter(m)
    m.status = "paused"
    m.lastMs = nil
    broadcastMeter(m)
    return { ok = true, meter = snapshot(m, true) }
end)

lib.callback.register("asx:jobs:taxi:meter:resume", function(src)
    if not lib.throttle("asx:jobs:taxi:meter", src, 8, 2) then
        return { ok = false, error = "slow down" }
    end
    local m, err = ownedMeter(src)
    if m == nil then
        return { ok = false, error = err }
    end
    if m.status ~= "paused" then
        return { ok = false, error = "meter is already running" }
    end
    local x, y, z = GetPlayerCoords(src)
    m.status = "running"
    m.lastMs = nowMs()
    m.lastX, m.lastY, m.lastZ = x, y, z
    broadcastMeter(m)
    return { ok = true, meter = snapshot(m, true) }
end)

lib.callback.register("asx:jobs:taxi:meter:reset", function(src)
    if not lib.throttle("asx:jobs:taxi:meter", src, 8, 2) then
        return { ok = false, error = "slow down" }
    end
    local m, err = ownedMeter(src)
    if m == nil then
        return { ok = false, error = err }
    end
    local x, y, z = GetPlayerCoords(src)
    m.distance = 0.0
    m.elapsed = 0.0
    m.fare = computeFare(0, 0, m.rates)
    m.lastX, m.lastY, m.lastZ = x, y, z
    m.lastMs = m.status == "running" and nowMs() or nil
    broadcastMeter(m)
    return { ok = true, meter = snapshot(m, true) }
end)

lib.callback.register("asx:jobs:taxi:meter:stop", function(src, targetPassenger)
    if not lib.throttle("asx:jobs:taxi:meter", src, 8, 2) then
        return { ok = false, error = "slow down" }
    end
    local m, err = ownedMeter(src)
    if m == nil then
        return { ok = false, error = err }
    end
    sampleMeter(m)
    prunePassengers(m)
    local fare = m.fare
    local dist = round1(m.distance)
    local elapsed = round1(m.elapsed)
    local billTarget = pickBillPassenger(m, targetPassenger)
    local billed, billId, billError = false, nil, nil
    if billTarget ~= nil and fare >= 1 then
        local label = formatLabel(dist, elapsed)
        local ok, r = pcall(function()
            return exports["asx-billing"]:SendBill(src, billTarget, fare, label, false)
        end)
        if ok and type(r) == "table" and r.ok then
            billed = true
            billId = r.value
        else
            billError = ok and type(r) == "table" and r.error or "billing unavailable"
        end
    end
    local summary = {
        fare = fare,
        distance = dist,
        elapsed = elapsed,
        billed = billed,
        billId = billId,
        passenger = billTarget,
        billError = billError,
    }
    clearMeter(src, true, summary)
    return {
        ok = true,
        fare = fare,
        distance = dist,
        elapsed = elapsed,
        billed = billed,
        billId = billId,
        passenger = billTarget,
        billError = billError,
    }
end)

--- Reports the player's current vehicle seat so passengers in the same vehicle see the meter.
--- Never grants control rights: driver authority stays strictly on meters[src].
lib.callback.register("asx:jobs:taxi:meter:seat", function(src, rawVehNetId, rawSeat, rawDriverHint)
    if not lib.throttle("asx:jobs:taxi:meter:seat", src, 12, 2) then
        return { ok = false, error = "slow down" }
    end
    if ASX.GetPlayerFromId(src) == nil then
        return { ok = false, error = "no character loaded" }
    end
    local vehNetId = validNetId(rawVehNetId)
    local seat = math.tointeger(tonumber(rawSeat))
    if vehNetId == nil or seat == nil or seat < 0 then
        playerVehicle[src] = nil
        if passengerOf[src] ~= nil then
            local drv = passengerOf[src]
            detachPassenger(src, true)
            if meters[drv] then
                broadcastMeter(meters[drv])
            end
        end
        return { ok = true, meter = nil }
    end
    local driverHint = math.tointeger(tonumber(rawDriverHint))
    playerVehicle[src] = { netId = vehNetId, seat = seat, driver = driverHint }

    if seat == 0 then
        -- Player is in the driver seat; detach any prior passenger view.
        if passengerOf[src] ~= nil then
            detachPassenger(src, true)
        end
        local m = meters[src]
        if m then
            if m.vehicleNetId == nil and (vehicleMeters[vehNetId] == nil or vehicleMeters[vehNetId] == src) then
                m.vehicleNetId = vehNetId
                vehicleMeters[vehNetId] = src
            end
            syncSeatedPassengers(m)
            sampleMeter(m)
            broadcastMeter(m)
            return { ok = true, meter = snapshot(m, true) }
        end
        return { ok = true, meter = nil }
    end

    -- Passenger seat (seat >= 1): look up the active meter for this vehicle or driver.
    local driverSrc = vehicleMeters[vehNetId]
    if driverSrc == nil and driverHint and meters[driverHint] then
        driverSrc = driverHint
    end
    local m = driverSrc and meters[driverSrc] or nil
    local reach = tonumber(M.passengerReach) or 6.0
    if m and m.driver ~= src and distanceBetween(m.driver, src) <= reach then
        attachPassenger(m, src)
        sampleMeter(m)
        broadcastMeter(m)
        return { ok = true, meter = snapshot(m, false) }
    end
    if passengerOf[src] ~= nil then
        detachPassenger(src, true)
    end
    return { ok = true, meter = nil }
end)

-- Periodic sampling & sync while at least one taxi meter is active ------------------------------

CreateThread(function()
    local interval = tonumber(M.tickMs) or 1000
    while true do
        Wait(interval)
        if next(meters) ~= nil then
            for driverSrc, m in pairs(meters) do
                if ASX.GetPlayerFromId(driverSrc) == nil then
                    clearMeter(driverSrc, true)
                else
                    prunePassengers(m)
                    syncSeatedPassengers(m)
                    if m.status == "running" then
                        sampleMeter(m)
                    end
                    broadcastMeter(m)
                end
            end
        end
    end
end)

-- Lifecycle cleanup -----------------------------------------------------------------------------

local function cleanupPlayer(src)
    src = tonumber(src)
    if src == nil then
        return
    end
    playerVehicle[src] = nil
    if passengerOf[src] ~= nil then
        local drv = passengerOf[src]
        detachPassenger(src, false)
        if meters[drv] then
            broadcastMeter(meters[drv])
        end
    end
    if meters[src] ~= nil then
        clearMeter(src, true)
    end
end

AddEventHandler("asx:setJob", function(src, job)
    src = tonumber(src)
    if src == nil or meters[src] == nil then
        return
    end
    if type(job) ~= "table" or job.name ~= (M.job or "taxi") or job.onduty ~= true then
        clearMeter(src, true)
    end
end)

AddEventHandler("asx:playerLogout", function(src)
    cleanupPlayer(src)
end)

AddEventHandler("playerDropped", function(playerId)
    cleanupPlayer(tonumber(playerId) or tonumber(source))
end)

AddEventHandler("onResourceStop", function(name)
    if name == GetCurrentResourceName() then
        for driverSrc in pairs(meters) do
            clearMeter(driverSrc, false)
        end
        playerVehicle = {}
    end
end)

-- Exports ---------------------------------------------------------------------------------------

--- Computes the integer taxi fare for a given distance (metres) and running time (seconds).
exports("CalculateTaxiFare", function(distance, elapsed)
    return computeFare(distance, elapsed, meterRates())
end)

--- Current taxi meter snapshot for a driver (isDriver=true) or attached passenger (isDriver=false).
exports("GetTaxiMeter", function(src)
    src = tonumber(src)
    if src == nil then
        return nil
    end
    local m = meters[src]
    if m then
        sampleMeter(m)
        return snapshot(m, true)
    end
    local drv = passengerOf[src]
    if drv and meters[drv] then
        sampleMeter(meters[drv])
        return snapshot(meters[drv], false)
    end
    return nil
end)
