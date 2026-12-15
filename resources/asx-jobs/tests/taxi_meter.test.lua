-- Taxi meter: fare math, pause/resume, passenger display, billing on stop,
-- strict driver-only control, and disconnect cleanup.
-- Runs after jobs.test.lua on the same server (player 1 is already loaded).

local function pause(seconds)
    local t = os.clock()
    while os.clock() - t < seconds do end
end

local function call(src, name, ...)
    pause(0.35)
    Test.advanceTicks(1, 50)
    local ok, res = Test.awaitCallback(src, name, ...)
    Test.assert(ok, name .. " raised: " .. tostring(res))
    if type(res) == "table" and res.__asxParts ~= nil then
        Test.advanceTicks(2, 50)
        local owner, id = "asx-" .. name:match("^asx:([%w]+):"), res.__asxParts
        res = Test.callServerExport(owner, "AsxWirePeek", id)
    end
    return res
end

local function core(name, ...)
    local r = Test.callServerExport("asx-core", name, ...)
    if type(r) == "table" and type(r.ok) == "boolean" then
        return r.ok, r.ok and r.value or r.error
    end
    return r
end

local spareId = 30
local function moveDriver(x, y, z)
    spareId = spareId + 1
    Test.setLocalPlayerPos(x, y, z)
    Test.connectPlayer(spareId, "Sync" .. spareId, ("cta:00000000000000%02x"):format(spareId))
    Test.advanceTicks(2, 50)
end

-- Prepare driver (player 1, already connected in jobs.test.lua) and passenger (player 10).
moveDriver(0.0, 0.0, 0.0)
Test.connectPlayer(10, "Passenger", "cta:00000000000000e1")
local okC, passCid = core("CreateCharacter", 10, {
    firstname = "Sam", lastname = "Rider", dob = "1992-05-10", sex = "m", height = 178, slot = 1,
})
Test.assert(okC, "passenger character created: " .. tostring(passCid))
core("LoadCharacter", 10, passCid)
Test.advanceTicks(2, 50)

-- 1. Pure fare math using asx-jobs's existing taxi rates (base 40, perMetre 2.0, perSecond 0.5).
local f0 = Test.callServerExport("asx-jobs", "CalculateTaxiFare", 0, 0)
Test.assertEq(f0, 40, "base fare at 0m, 0s")
local fDist = Test.callServerExport("asx-jobs", "CalculateTaxiFare", 50, 0)
Test.assertEq(fDist, 140, "base 40 + 50m * 2.0 = 140")
local fTime = Test.callServerExport("asx-jobs", "CalculateTaxiFare", 0, 20)
Test.assertEq(fTime, 50, "base 40 + 20s * 0.5 = 50")
local fBoth = Test.callServerExport("asx-jobs", "CalculateTaxiFare", 100, 60)
Test.assertEq(fBoth, 270, "base 40 + 100m * 2.0 + 60s * 0.5 = 270")

-- 2. Job & duty gating: off-duty driver cannot start the meter.
core("SetJob", 1, "taxi", 0)
core("SetDuty", 1, false)
Test.advanceTicks(2, 50)
local r = call(1, "asx:jobs:taxi:meter:start", 901)
Test.assert(not r.ok and r.error == "go on duty first", "off-duty cannot start meter: " .. tostring(r.error))

-- Clock on duty as taxi driver.
local okDuty = core("SetDuty", 1, true)
Test.assert(okDuty, "driver clocked in")
Test.advanceTicks(2, 50)

-- 3. Start meter, drive 20m over ~1.5s, verify live server fare = base + distance + time.
r = call(1, "asx:jobs:taxi:meter:start", 901)
Test.assert(r.ok and type(r.meter) == "table", "meter started: " .. tostring(r.error))
Test.assertEq(r.meter.status, "running", "meter running")
Test.assertEq(r.meter.fare, 40, "initial fare is base fare")
Test.assertEq(r.meter.isDriver, true, "driver gets driver view")

pause(1.2)
moveDriver(0.0, 20.0, 0.0)
local snap1 = Test.callServerExport("asx-jobs", "GetTaxiMeter", 1)
Test.assert(snap1 ~= nil, "active meter readable")
Test.assert(snap1.distance >= 19.5 and snap1.distance <= 20.5, "distance ~20m, got " .. tostring(snap1.distance))
Test.assert(snap1.elapsed >= 1.0, "elapsed >= 1.0s, got " .. tostring(snap1.elapsed))
local expected1 = Test.callServerExport("asx-jobs", "CalculateTaxiFare", snap1.distance, snap1.elapsed)
Test.assertEq(snap1.fare, expected1, "fare matches base + distance + time")
Test.assert(snap1.fare >= 80, "fare increased with 20m drive: " .. tostring(snap1.fare))

-- 4. Pause/resume: neither paused time nor paused distance is charged.
r = call(1, "asx:jobs:taxi:meter:pause")
Test.assert(r.ok and r.meter.status == "paused", "meter paused: " .. tostring(r.error))
local pausedDist = r.meter.distance
local pausedTime = r.meter.elapsed
local pausedFare = r.meter.fare

-- Wait and move 25m while paused!
pause(1.2)
moveDriver(0.0, 45.0, 0.0)
local snapPaused = Test.callServerExport("asx-jobs", "GetTaxiMeter", 1)
Test.assertEq(snapPaused.status, "paused", "still paused")
Test.assertEq(snapPaused.distance, pausedDist, "paused distance must not increase")
Test.assertEq(snapPaused.elapsed, pausedTime, "paused elapsed time must not increase")
Test.assertEq(snapPaused.fare, pausedFare, "paused fare must not increase")

-- Resume from (0, 45, 0): must NOT retroactively add the 25m moved while paused.
r = call(1, "asx:jobs:taxi:meter:resume")
Test.assert(r.ok and r.meter.status == "running", "meter resumed: " .. tostring(r.error))
Test.assertEq(r.meter.distance, pausedDist, "resume does not retroactively charge paused movement")
Test.assertEq(r.meter.elapsed, pausedTime, "resume does not retroactively charge paused time")

-- Drive 10m after resume: ONLY the new 10m and new time are added.
pause(1.0)
moveDriver(0.0, 55.0, 0.0)
local snapResumed = Test.callServerExport("asx-jobs", "GetTaxiMeter", 1)
local addedDist = snapResumed.distance - pausedDist
Test.assert(addedDist >= 9.5 and addedDist <= 10.5, "only post-resume distance added, got " .. tostring(addedDist))
Test.assert(snapResumed.elapsed > pausedTime + 0.8, "post-resume time added")
Test.assert(snapResumed.fare > pausedFare, "fare increased after resume")

-- 5. Reset: clears distance & elapsed back to 0 and fare back to baseFare.
r = call(1, "asx:jobs:taxi:meter:reset")
Test.assert(r.ok and r.meter.distance == 0 and r.meter.elapsed == 0 and r.meter.fare == 40, "meter reset")

-- Stopping with NO passenger attached must NOT bill or mint money.
local driverBankBeforeEmpty = core("GetMoney", 1, "bank")
r = call(1, "asx:jobs:taxi:meter:stop")
Test.assert(r.ok and r.billed == false, "empty taxi stop does not bill")
Test.assertEq(core("GetMoney", 1, "bank"), driverBankBeforeEmpty, "empty taxi stop does not mint money")
Test.assert(Test.callServerExport("asx-jobs", "GetTaxiMeter", 1) == nil, "meter cleared after stop")

-- 6. Passenger visibility + strict server authority (passenger CANNOT control meter)
--    + payment on stop via existing asx-billing path.
moveDriver(0.0, 0.0, 0.0)
r = call(1, "asx:jobs:taxi:meter:start", 902)
Test.assert(r.ok, "second trip started")

-- Passenger joins seat 1 of vehicle 902 (at (0, 0, 0), right next to driver).
r = call(10, "asx:jobs:taxi:meter:seat", 902, 1, 1)
Test.assert(r.ok and type(r.meter) == "table", "passenger attached to meter: " .. tostring(r.error))
Test.assertEq(r.meter.isDriver, false, "passenger gets read-only passenger view")
Test.assertEq(r.meter.driver, 1, "meter belongs to driver 1")

local passSnap = Test.callServerExport("asx-jobs", "GetTaxiMeter", 10)
Test.assert(passSnap ~= nil and passSnap.isDriver == false, "GetTaxiMeter returns passenger view")

-- Even if passenger also switches to on-duty taxi, they CANNOT hijack the driver's meter!
core("SetJob", 10, "taxi", 0)
core("SetDuty", 10, true)
Test.advanceTicks(2, 50)

local pStart = call(10, "asx:jobs:taxi:meter:start", 902)
Test.assert(not pStart.ok, "passenger cannot start meter in driver's taxi")
local pPause = call(10, "asx:jobs:taxi:meter:pause", 1)
Test.assert(not pPause.ok, "passenger cannot pause driver's meter")
local pResume = call(10, "asx:jobs:taxi:meter:resume", 1)
Test.assert(not pResume.ok, "passenger cannot resume driver's meter")
local pReset = call(10, "asx:jobs:taxi:meter:reset", 1)
Test.assert(not pReset.ok, "passenger cannot reset driver's meter")
local pStop = call(10, "asx:jobs:taxi:meter:stop", 1)
Test.assert(not pStop.ok, "passenger cannot stop driver's meter")

local stillRunning = Test.callServerExport("asx-jobs", "GetTaxiMeter", 1)
Test.assert(stillRunning ~= nil and stillRunning.status == "running", "driver meter untouched by passenger attempts")

-- Reset passenger back to civilian and drive a short loop staying near (0, 0, 0) for billing reach.
core("SetJob", 10, "unemployed", 0)
Test.advanceTicks(2, 50)
pause(0.6)
moveDriver(4.0, 0.0, 0.0)
pause(0.6)
moveDriver(4.0, 4.0, 0.0)
pause(0.6)
moveDriver(0.0, 0.0, 0.0)

-- Driver stops the meter -> bills passenger via asx-billing.
local driverBankBefore = core("GetMoney", 1, "bank")
local passBankBefore = core("GetMoney", 10, "bank")
local stopRes = call(1, "asx:jobs:taxi:meter:stop")
Test.assert(stopRes.ok, "driver stopped meter: " .. tostring(stopRes.error))
Test.assert(stopRes.billed == true and tonumber(stopRes.billId) ~= nil, "passenger billed via asx-billing: " .. tostring(stopRes.billError))
Test.assert(stopRes.fare > 40, "trip fare > base fare: " .. tostring(stopRes.fare))
Test.assertEq(stopRes.passenger, 10, "billed passenger 10")
Test.assert(Test.callServerExport("asx-jobs", "GetTaxiMeter", 1) == nil, "driver meter cleared on stop")
Test.assert(Test.callServerExport("asx-jobs", "GetTaxiMeter", 10) == nil, "passenger meter cleared on stop")

-- Confirm the invoice exists in asx-billing and pays the driver when settled.
local bills = Test.callServerExport("asx-billing", "GetBills", passCid)
Test.assert(bills ~= nil and #bills.toPay >= 1, "bill present in asx-billing")
local foundBill = nil
for _, b in ipairs(bills.toPay) do
    if b.id == stopRes.billId then
        foundBill = b
        break
    end
end
Test.assert(foundBill ~= nil and foundBill.amount == stopRes.fare and foundBill.status == "unpaid", "exact fare bill created")

local payRes = call(10, "asx:billing:pay", stopRes.billId, "bank")
Test.assert(payRes.ok, "passenger paid taxi bill: " .. tostring(payRes.error))
Test.assertEq(core("GetMoney", 10, "bank"), passBankBefore - stopRes.fare, "passenger charged exact fare")
Test.assertEq(core("GetMoney", 1, "bank"), driverBankBefore + stopRes.fare, "driver paid exact fare")

-- 7. Disconnect, logout, and off-duty cleanup.
-- 7a. Driver clocks off duty -> active meter cleaned up and passenger detached.
r = call(1, "asx:jobs:taxi:meter:start", 903)
Test.assert(r.ok, "third trip started")
r = call(10, "asx:jobs:taxi:meter:seat", 903, 1, 1)
Test.assert(r.ok and r.meter ~= nil, "passenger attached for off-duty check")
core("SetDuty", 1, false)
Test.advanceTicks(2, 50)
Test.assert(Test.callServerExport("asx-jobs", "GetTaxiMeter", 1) == nil, "off-duty ends active taxi meter")
Test.assert(Test.callServerExport("asx-jobs", "GetTaxiMeter", 10) == nil, "passenger detached when driver goes off duty")

-- 7b. Passenger disconnects -> detached cleanly while driver's meter keeps running.
core("SetDuty", 1, true)
Test.advanceTicks(2, 50)
r = call(1, "asx:jobs:taxi:meter:start", 904)
Test.assert(r.ok, "fourth trip started")
r = call(10, "asx:jobs:taxi:meter:seat", 904, 1, 1)
Test.assert(r.ok and r.meter ~= nil, "passenger attached for disconnect check")

Test.assert(Test.callServerExport("asx-jobs", "AsxEngineEmit", "playerDropped", 10, "disconnected"), "emit passenger drop")
Test.advanceTicks(2, 50)
Test.assert(Test.callServerExport("asx-jobs", "GetTaxiMeter", 10) == nil, "dropped passenger detached")
local afterPassDrop = Test.callServerExport("asx-jobs", "GetTaxiMeter", 1)
Test.assert(afterPassDrop ~= nil and afterPassDrop.status == "running" and afterPassDrop.passengers == 0, "driver meter survives passenger disconnect")

-- 7c. Driver disconnects -> active meter cleaned up completely and passenger detached.
core("LoadCharacter", 10, passCid)
Test.advanceTicks(2, 50)
r = call(10, "asx:jobs:taxi:meter:seat", 904, 1, 1)
Test.assert(r.ok and r.meter ~= nil, "passenger re-attached for driver disconnect check")
Test.assert(Test.callServerExport("asx-jobs", "AsxEngineEmit", "playerDropped", 1, "disconnected"), "emit driver drop")
Test.advanceTicks(2, 50)
Test.assert(Test.callServerExport("asx-jobs", "GetTaxiMeter", 1) == nil, "dropped driver meter cleaned up")
Test.assert(Test.callServerExport("asx-jobs", "GetTaxiMeter", 10) == nil, "passenger detached on driver disconnect")
