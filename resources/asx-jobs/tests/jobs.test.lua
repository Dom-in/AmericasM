-- Duty permissions and deliveries.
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
Test.assert(not r.ok and r.error == "this is not the drop-off", "must be at the stop")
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
