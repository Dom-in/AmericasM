-- Features waiting on engine natives: each must say "not available" without them, and work
-- with them. Stand-in natives come from AsxEngineStub; shot reports from AsxEngineEmit.
local function pause(seconds)
    local t = os.clock()
    while os.clock() - t < seconds do end
end
local function call(src, name, ...)
    pause(0.4)
    Test.advanceTicks(1, 50)
    local ok, res = Test.awaitCallback(src, name, ...)
    Test.assert(ok, name .. " raised: " .. tostring(res))
    if type(res) == "table" and res.__asxParts ~= nil then
        Test.advanceTicks(2, 50)
        local owner = "asx-" .. name:match("^asx:([%w]+):")
        res = Test.callServerExport(owner, "AsxWirePeek", res.__asxParts)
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
local function inv(name, ...)
    local r = Test.callServerExport("asx-inventory", name, ...)
    if type(r) == "table" and type(r.ok) == "boolean" then
        return r.ok, r.ok and r.value or r.error
    end
    return r
end
local function stub(res, name, ret)
    Test.assert(Test.callServerExport(res, "AsxEngineStub", name, "stub", ret), "stub " .. name .. " in " .. res)
end
local function calls(res)
    return Test.callServerExport(res, "AsxEngineCalls")
end
local function find(list, name)
    for _, c in ipairs(list) do
        if c.name == name then
            return c
        end
    end
end

Test.advanceTicks(40, 50)
Test.connectPlayer(1, "Cop", "cta:00000000000000c1")
core("UnloadCharacter", 1, "switch")
local _, cop = core("CreateCharacter", 1, { firstname = "Rae", lastname = "Kent", dob = "1985-05-05", sex = "f", height = 170, slot = 3 })
Test.assert(core("LoadCharacter", 1, cop) == true, "cop loaded")
Test.connectPlayer(20, "Suspect", "cta:0000000000000e20")
local _, sus = core("CreateCharacter", 20, { firstname = "Lee", lastname = "Dorn", dob = "1991-01-01", sex = "m", height = 180, slot = 1 })
Test.assert(core("LoadCharacter", 20, sus) == true, "suspect loaded")
Test.setLocalPlayerPos(0.0, 0.0, 0.0)
Test.connectPlayer(21, "Spare", "cta:0000000000000e21")
Test.advanceTicks(2, 50)
core("SetJob", 1, "police", 0)
core("SetDuty", 1, true)
Test.advanceTicks(2, 50)
local made = Test.callServerExport("asx-vehicles", "CreateOwned", cop, "sultan", "truck_route")
Test.assert(made.ok, "car created")
local sp = Test.callServerExport("asx-vehicles", "Spawn", 1, made.value, 1.5, 0.0, 0.0, 0.0)
Test.assert(sp.ok, "car spawned: " .. tostring(sp.error))
Test.advanceTicks(3, 50)

-- T-017 seat in a car ----------------------------------------------------------------------------
Test.callServerExport("asx-police", "AsxEngineStub", "SetPedIntoVehicle", "absent")
local r = call(1, "asx:police:cuff")
Test.assert(r.ok, "cuffed: " .. tostring(r.error))
r = call(1, "asx:police:seat")
Test.assert(not r.ok and r.error:find("not available"), "no engine native: " .. tostring(r.error))
stub("asx-police", "SetPedIntoVehicle", true)
stub("asx-police", "TaskLeaveVehicle", true)
calls("asx-police")
r = call(1, "asx:police:seat")
Test.assert(r.ok and r.plate == made.value, "seated: " .. tostring(r.error))
local seatCall = find(calls("asx-police"), "SetPedIntoVehicle")
Test.assert(seatCall and seatCall.args[3] == 1, "put in a rear seat")
r = call(1, "asx:police:unseat")
Test.assert(r.ok, "taken out: " .. tostring(r.error))
Test.assert(find(calls("asx-police"), "TaskLeaveVehicle") ~= nil, "leave-vehicle native used")
r = call(1, "asx:police:unseat")
Test.assert(not r.ok and r.error == "nobody is held in that car", "nobody left in the car")
call(1, "asx:police:cuff") -- uncuff

-- T-016 shots fired: dispatch ---------------------------------------------------------------------
local before = #Test.callServerExport("asx-police", "RecentCalls")
Test.callServerExport("asx-police", "AsxEngineEmit", "americasm:shotFired", 20, { weapon = 703302368, x = 5.0, y = 6.0, z = 0.0, count = 3 })
local recent = Test.callServerExport("asx-police", "RecentCalls")
Test.assertEq(#recent, before + 1, "shots fired call")
Test.assertEq(recent[#recent].kind, "shots", "kind shots")
Test.assertEq(recent[#recent].x, 5.0, "at the shooter")
Test.callServerExport("asx-police", "AsxEngineEmit", "americasm:shotFired", 20, { weapon = 703302368, x = 5.0, y = 6.0, z = 0.0 })
Test.assertEq(#Test.callServerExport("asx-police", "RecentCalls"), before + 1, "one call per shooter per minute")
Test.callServerExport("asx-police", "AsxEngineEmit", "americasm:shotFired", { source = 1, weaponHash = 703302368, pos = { x = 1, y = 1, z = 0 } })
Test.assertEq(#Test.callServerExport("asx-police", "RecentCalls"), before + 1, "officers on duty set off no call")

-- T-016 shots fired: rounds and wear --------------------------------------------------------------
Test.advanceTicks(45, 50) -- the shots above are written before the suspect gets a gun
local pockets = inv("PlayerInventoryId", 20)
Test.assert(inv("AddItem", pockets, "weapon_pistol", 1) == true, "pistol")
-- The shot reports above reached every resource, so item ammo is on: no rounds, no gun.
Test.assertEq(#Test.callServerExport("asx-inventory", "ArmedWeapons", 20), 0, "no rounds yet: holstered")
-- Positional payload shape, with no rounds to spend: nothing breaks.
Test.callServerExport("asx-inventory", "AsxEngineEmit", "americasm:shotFired", 20, 703302368, 0.0, 0.0, 0.0, false, nil, 2)
Test.advanceTicks(45, 50)
Test.assert(inv("AddItem", pockets, "ammo_pistol", 20) == true, "rounds")
Test.callServerExport("asx-inventory", "AsxEngineEmit", "americasm:shotFired", { source = 20, weapon = 703302368, count = 5 })
Test.advanceTicks(45, 50)
Test.assertEq(inv("GetItemCount", pockets, "ammo_pistol"), 15, "five rounds used")
local gun
for _, s in ipairs(inv("GetInventory", pockets).slots) do
    if s.item == "weapon_pistol" then
        gun = s
    end
end
Test.assertEq(gun.metadata.durability, 99.3, "worn by seven shots (2 + 5)")
Test.callServerExport("asx-inventory", "AsxEngineEmit", "americasm:shotFired", 20, { weapon = 703302368, count = 15 })
Test.advanceTicks(45, 50)
Test.assertEq(inv("GetItemCount", pockets, "ammo_pistol"), 0, "out of rounds")
Test.assertEq(#Test.callServerExport("asx-inventory", "ArmedWeapons", 20), 0, "no rounds: holstered")
Test.assert(inv("AddItem", pockets, "ammo_pistol", 12) == true, "reloaded")
local armedNow = Test.callServerExport("asx-inventory", "ArmedWeapons", 20)
Test.assertEq(armedNow[1], 703302368, "armed again with rounds")

-- T-018 mechanic ------------------------------------------------------------------------------------
local avail = Test.callServerExport("asx-mechanic", "Available")
Test.assert(not avail.repair and not avail.inspect, "no vehicle natives in this build")
core("SetDuty", 1, false)
core("SetJob", 1, "mechanic", 1)
core("SetDuty", 1, true)
Test.advanceTicks(2, 50)
r = call(1, "asx:mechanic:repair")
Test.assert(not r.ok and r.error:find("not available"), "repair unavailable: " .. tostring(r.error))
stub("asx-mechanic", "GetVehicleEngineHealth", 300.0)
stub("asx-mechanic", "GetVehicleBodyHealth", 500.0)
stub("asx-mechanic", "GetVehicleDirtLevel", 7.5)
stub("asx-mechanic", "SetVehicleFixed", nil)
stub("asx-mechanic", "SetVehicleEngineHealth", nil)
stub("asx-mechanic", "SetVehicleDirtLevel", nil)
calls("asx-mechanic")
r = call(1, "asx:mechanic:inspect")
Test.assert(r.ok and r.engine == 300 and r.body == 500 and r.dirt == 7.5, "inspected: " .. tostring(r.error))
r = call(1, "asx:mechanic:repair")
Test.assert(not r.ok and r.error == "you need a repair kit", "kit needed: " .. tostring(r.error))
local mine = inv("PlayerInventoryId", 1)
Test.assert(inv("AddItem", mine, "repairkit", 2) == true, "kits")
r = call(1, "asx:mechanic:repair")
Test.assert(r.ok, "repaired: " .. tostring(r.error))
Test.assertEq(inv("GetItemCount", mine, "repairkit"), 1, "one kit used")
r = call(1, "asx:mechanic:clean")
Test.assert(r.ok, "cleaned")
local log = calls("asx-mechanic")
Test.assert(find(log, "SetVehicleFixed") ~= nil, "fixed through the engine")
local dirt = find(log, "SetVehicleDirtLevel")
Test.assert(dirt and dirt.args[2] == 0.0, "dirt set to zero")
-- Anyone's repair kit: patches a broken engine.
core("SetDuty", 1, false)
local kitSlot
for _, s in ipairs(inv("GetInventory", mine).slots) do
    if s.item == "repairkit" then
        kitSlot = s.slot
    end
end
r = call(1, "asx:inventory:use", kitSlot)
Test.assert(r.ok, "kit used: " .. tostring(r.error))
Test.advanceTicks(2, 50)
local patch = find(calls("asx-mechanic"), "SetVehicleEngineHealth")
Test.assert(patch and patch.args[2] == 650.0, "engine patched to 650")
Test.assertEq(inv("GetItemCount", mine, "repairkit"), 0, "kit used up")
-- Without the natives a kit comes back.
Test.callServerExport("asx-mechanic", "AsxEngineStub", "SetVehicleEngineHealth", "absent")
Test.assert(inv("AddItem", mine, "repairkit", 1) == true, "another kit")
for _, s in ipairs(inv("GetInventory", mine).slots) do
    if s.item == "repairkit" then
        kitSlot = s.slot
    end
end
call(1, "asx:inventory:use", kitSlot)
Test.advanceTicks(2, 50)
Test.assertEq(inv("GetItemCount", mine, "repairkit"), 1, "kit given back")
