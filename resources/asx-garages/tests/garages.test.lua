-- Take out, park, police impound and pay to release.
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
local spare = 80
local function moveTo(x, y, z)
    Test.setLocalPlayerPos(x, y, z)
    spare = spare + 1
    Test.connectPlayer(spare, "Spare" .. spare, ("cta:00000000000000%02x"):format(spare))
    Test.advanceTicks(2, 50)
end

Test.advanceTicks(40, 50)
Test.connectPlayer(1, "Owner", "cta:00000000000000b1")
local _, owner = core("CreateCharacter", 1, { firstname = "Ava", lastname = "Lind", dob = "1990-01-01", sex = "f", height = 168, slot = 1 })
core("LoadCharacter", 1, owner)
local res = Test.callServerExport("asx-vehicles", "CreateOwned", owner, "sultan", "truck_route")
Test.assert(res.ok, "car created")
local plate = res.value

local r = call(1, "asx:garages:open", "truck_route")
Test.assert(not r.ok, "too far from the garage")
moveTo(-5311.0, 3416.0, 65.4)
r = call(1, "asx:garages:open", "truck_route")
Test.assert(r.ok and #r.vehicles == 1 and r.vehicles[1].here, ("car is here: %s %s %s"):format(tostring(r.error), tostring(r.vehicles and #r.vehicles), tostring(r.vehicles and r.vehicles[1] and r.vehicles[1].garage)))
r = call(1, "asx:garages:takeout", "loading_bay", plate)
Test.assert(not r.ok, "wrong garage")
r = call(1, "asx:garages:takeout", "truck_route", plate)
Test.assert(r.ok and r.vehicles[1].state == "out", "taken out: " .. tostring(r.error))
Test.assertEq(r.parkable, plate, "can park it again")
r = call(1, "asx:garages:takeout", "truck_route", plate)
Test.assert(not r.ok, "cannot take out twice")
r = call(1, "asx:garages:park", "truck_route")
Test.assert(r.ok and r.vehicles[1].state == "stored", "parked")
r = call(1, "asx:garages:takeout", "truck_route", plate)
Test.assert(r.ok, "out again")

-- Police impound: civilians cannot, police on duty can.
r = call(1, "asx:garages:impound")
Test.assert(not r.ok, "civilian cannot impound")
core("SetJob", 1, "police", 1)
core("SetDuty", 1, true)
r = call(1, "asx:garages:impound")
Test.assert(r.ok and r.plate == plate, "impounded: " .. tostring(r.error))

-- Release at the impound lot.
r = call(1, "asx:garages:release", plate, "bank")
Test.assert(not r.ok, "release needs the impound lot")
moveTo(-5281.5, 3434.0, 65.8)
r = call(1, "asx:garages:open", "impound")
Test.assert(r.ok and r.vehicles[1].state == "impound" and r.vehicles[1].fee == 500, "listed at impound")
core("RemoveMoney", 1, "cash", 100, "test")
r = call(1, "asx:garages:release", plate, "cash")
Test.assert(not r.ok and r.error == "not enough money", "cash too short")
r = call(1, "asx:garages:release", plate, "bank")
Test.assert(r.ok, "released: " .. tostring(r.error))
Test.assertEq(core("GetMoney", 1, "bank"), 4500, "fee paid")
Test.assertEq(r.vehicles[1].state, "stored", "stored again")
Test.assertEq(r.vehicles[1].garage, "truck_route", "sent to the release garage")
r = call(1, "asx:garages:release", plate, "bank")
Test.assert(not r.ok, "cannot release twice")
Test.assertEq(core("GetMoney", 1, "bank"), 4500, "charged once")

-- Job garages: service vehicles for on-duty members, never written as owned cars.
local function ownedCount()
    return #Test.callServerExport("asx-vehicles", "GetOwned", owner)
end
core("SetJob", 1, "unemployed", 0)
moveTo(-5290.0, 3511.0, 67.0)
local before = ownedCount()
r = call(1, "asx:garages:takeout", "police_garage", "police")
Test.assert(not r.ok, "wrong job rejected")
core("SetJob", 1, "police", 1)
core("SetDuty", 1, false)
r = call(1, "asx:garages:takeout", "police_garage", "police")
Test.assert(not r.ok, "off duty rejected")
core("SetDuty", 1, true)
r = call(1, "asx:garages:takeout", "police_garage", "ambulance")
Test.assert(not r.ok, "model not on this garage's list")
r = call(1, "asx:garages:takeout", "police_garage", "police")
Test.assert(r.ok and r.parkable ~= nil, "on duty gets a service vehicle: " .. tostring(r.error))
r = call(1, "asx:garages:takeout", "police_garage", "cruiser")
Test.assert(not r.ok, "second takeout rejected")
r = call(1, "asx:garages:park", "police_garage")
Test.assert(r.ok and r.parkable == nil, "parked service vehicle despawns: " .. tostring(r.error))
r = call(1, "asx:garages:takeout", "police_garage", "cruiser")
Test.assert(r.ok, "can take another after returning")
core("SetDuty", 1, false)
Test.advanceTicks(2, 50)
Test.assert(Test.callServerExport("asx-vehicles", "GetSpawned", r.parkable) == nil, "going off duty removes it")
Test.assertEq(ownedCount(), before, "nothing written to owned vehicles")
