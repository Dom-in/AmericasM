-- Duty permissions and route jobs.
local function pause(seconds)
    local t = os.clock()
    while os.clock() - t < seconds do end
end
local function call(src, name, ...)
    pause(0.35)
    Test.advanceTicks(1, 50)
    local ok, res = Test.awaitCallback(src, name, ...)
    Test.assert(ok, name .. " raised: " .. tostring(res))
    -- A reply too big for one engine event arrives as a marker; read the value it stands for.
    -- (big_replies.test.lua covers the client fetching the parts.)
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

Test.advanceTicks(40, 50)
Test.setLocalPlayerPos(-5351.0, 3492.5, 66.8) -- Harbor Plaza: not a delivery stop
Test.connectPlayer(1, "Worker", "cta:00000000000000d9")
local _, cid = core("CreateCharacter", 1, { firstname = "Jo", lastname = "Hart", dob = "1990-01-01", sex = "x", height = 175, slot = 1 })
core("LoadCharacter", 1, cid)
-- The server copy of positions refreshes when someone connects.
Test.setLocalPlayerPos(-5351.0, 3492.5, 66.8) -- Harbor Plaza: not a delivery stop
Test.connectPlayer(5, "Spare0", "cta:00000000000000dd")
Test.advanceTicks(2, 50)

-- Duty.
core("SetJob", 1, "ambulance", 1)
Test.advanceTicks(2, 50)
Test.assert(not Test.callServerExport("asx-jobs", "Can", 1, "medical.revive"), "off duty: no revive")
local okDuty, err = core("SetDuty", 1, true)
Test.assert(okDuty, "clocked in: " .. tostring(err))
Test.advanceTicks(2, 50)
Test.assert(Test.callServerExport("asx-jobs", "Can", 1, "medical.revive"), "on duty: may revive")
Test.assert(core("SetDuty", 1, false), "clocked out")
Test.advanceTicks(2, 50)
Test.assert(not Test.callServerExport("asx-jobs", "Can", 1, "medical.revive"), "off duty again")

-- Deliveries.
local r = call(1, "asx:jobs:delivery:drop")
Test.assert(not r.ok, "no shift yet")
r = call(1, "asx:jobs:delivery:start")
Test.assert(r.ok and r.shift.stop.label, "shift started")
local bank = core("GetMoney", 1, "bank")
r = call(1, "asx:jobs:delivery:drop")
Test.assert(not r.ok and r.error == "this is not the stop", "must be at the stop")
-- Drive (wait) to the stop, then drop.
local target = r and Test.callServerExport("asx-jobs", "GetDelivery", 1).stop
pause(2.2)
Test.setLocalPlayerPos(target.x, target.y, target.z)
Test.connectPlayer(2, "Spare", "cta:00000000000000da")
Test.advanceTicks(2, 50)
r = call(1, "asx:jobs:delivery:drop")
Test.assert(r.ok and r.shift.drops == 1, "delivered: " .. tostring(r.error))
Test.assertEq(core("GetMoney", 1, "bank"), bank + 120, "paid")
-- Ending a shift gives a summary and stops paying.
r = call(1, "asx:jobs:delivery:stop")
Test.assert(r.ok and r.earned == 120 and r.drops == 1, "shift summary")
Test.assert(Test.callServerExport("asx-jobs", "GetDelivery", 1) == nil, "shift over")
r = call(1, "asx:jobs:delivery:drop")
Test.assert(not r.ok, "no pay after the shift")

-- Other routes: one shift at a time; taxi fares need the taxi job on duty; trucking pays only
-- when arriving in a vehicle (the test cannot seat a player, so only the refusal is checked).
r = call(1, "asx:jobs:taxi:start")
Test.assert(not r.ok and r.error == "go on duty first", "taxi needs the job: " .. tostring(r.error))
r = call(1, "asx:jobs:trucking:start")
Test.assert(r.ok and r.shift.kind == "trucking" and r.shift.pay == 150, "trucking started, first stop pays the flat rate")
r = call(1, "asx:jobs:delivery:start")
Test.assert(not r.ok and r.error == "finish your trucking shift first", "one shift at a time: " .. tostring(r.error))
Test.assert(Test.callServerExport("asx-jobs", "GetDelivery", 1) == nil, "a trucking shift is not a delivery")
local truckStop = Test.callServerExport("asx-jobs", "GetRoute", 1).stop
pause(2.2)
Test.setLocalPlayerPos(truckStop.x, truckStop.y, truckStop.z)
Test.connectPlayer(3, "Spare2", "cta:00000000000000db")
Test.advanceTicks(2, 50)
bank = core("GetMoney", 1, "bank")
r = call(1, "asx:jobs:trucking:drop")
Test.assert(not r.ok and r.error == "arrive in a vehicle", "on foot is not paid: " .. tostring(r.error))
Test.assertEq(core("GetMoney", 1, "bank"), bank, "nothing paid on foot")
r = call(1, "asx:jobs:trucking:stop")
Test.assert(r.ok and r.drops == 0, "trucking stopped")
core("SetJob", 1, "taxi", 0)
core("SetDuty", 1, true)
Test.advanceTicks(2, 50)
r = call(1, "asx:jobs:taxi:start")
Test.assert(r.ok and r.shift.kind == "taxi" and r.shift.pay == 40, "taxi fares on duty: " .. tostring(r.error))
core("SetDuty", 1, false)
Test.advanceTicks(2, 50)
r = call(1, "asx:jobs:taxi:drop")
Test.assert(not r.ok and r.error == "go on duty first", "off duty ends fares")
Test.assert(Test.callServerExport("asx-jobs", "GetRoute", 1) == nil, "taxi shift over")
