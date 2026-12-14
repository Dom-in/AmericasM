-- Headless checks for the FiveM compatibility layer (`americasm-cli test resources/americasm-compat-fivem`).

local function expectSelfTest(side, result)
    Test.assert(type(result) == "table", side .. " SelfTest returned a table")
    if not result.ok then
        local failures = result.failures or {}
        error(side .. " SelfTest failed: " .. table.concat(failures, "; "))
    end
    Test.assert((result.checks or 0) >= 20, side .. " SelfTest ran its checks")
end

expectSelfTest("server", Test.callServerExport("americasm-compat-fivem", "SelfTest"))
expectSelfTest("client", Test.callClientExport("americasm-compat-fivem", "SelfTest"))

Test.connectPlayer(3, "Alice")
Test.connectPlayer(7, "Bob")
Test.advanceTicks(2)

local players = Test.callServerExport("americasm-compat-fivem", "GetPlayers")
Test.assert(type(players) == "table", "GetPlayers returns a list")
local seen = {}
for _, id in ipairs(players) do
    seen[id] = true
end
Test.assert(seen[3] and seen[7], "GetPlayers lists connected players")

-- Looks: with no character creator running, players may change their look from client
-- scripts; a request with junk fields is cleaned and does not error.
Test.assert(Test.callServerExport("americasm-compat-fivem", "ClientAppearanceAllowed", 3) == true,
    "client looks are allowed when the character creator is not running")
Test.triggerServerEvent(3, "americasm-compat:appearance", { top = 2, evil = "x", model = "mp_m_freemode_01" })
Test.advanceTicks(1)

-- DrawMarker: the same marker drawn again stays one marker; markers go away once scripts
-- stop drawing them.
local function draw(markerType, x)
    Test.callClientExport("americasm-compat-fivem", "DrawMarker", markerType, x, 20.0, 30.0,
        0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 1.5, 1.5, 1.0, 255, 0, 0, 200)
end
local function markerCount()
    return Test.callClientExport("americasm-compat-fivem", "DrawnMarkerCount")
end
draw(1, 10.0)
draw(1, 10.0)
Test.assertEq(markerCount(), 1, "a marker drawn twice is one marker")
draw(2, 40.0)
Test.assertEq(markerCount(), 2, "a second marker is added")
Test.advanceTicks(40, 50)
Test.assertEq(markerCount(), 0, "markers are removed once scripts stop drawing them")

-- Vehicles from converted resources' vehicles.meta are listed and found by model name.
Test.assertEq(Test.callServerExport("americasm-compat-fivem", "RegisterDataVehicles", "my-cars", {
    { model = "MyCar", name = "MYCAR", type = "VEHICLE_TYPE_CAR", class = "VC_SUPER" },
    { model = "mybike", name = "MYBIKE", type = "VEHICLE_TYPE_BIKE" },
}), 2, "vehicles registered")
local found = Test.callServerExport("americasm-compat-fivem", "FindDataVehicle", "MYCAR")
Test.assert(type(found) == "table" and found.model == "mycar" and found.resource == "my-cars", "vehicle found by model name")
Test.assertEq(#Test.callServerExport("americasm-compat-fivem", "GetDataVehicles"), 2, "vehicles listed")

-- Motion from position samples: 0.5 m per 100 ms reads 5 m/s; a teleport or a sample older
-- than a second restarts the measurement instead of reporting a wrong speed.
local function step(m, x, t)
    return Test.callClientExport("americasm-compat-fivem", "MotionStep", m, x, 0.0, 0.0, t)
end
local m = step(nil, 0.0, 1000)
Test.assertEq(m.vx, 0.0, "the first sample has no speed")
for i = 1, 10 do
    m = step(m, i * 0.5, 1000 + i * 100)
end
Test.assert(math.abs(m.vx - 5.0) < 1e-6 and m.vy == 0.0, "walking 0.5 m per 100 ms reads 5 m/s")
Test.assertEq(step(m, m.x, m.t).vx, m.vx, "a second sample at the same time keeps the speed")
Test.assertEq(step(m, m.x + 500.0, m.t + 100).vx, 0.0, "a teleport is not reported as speed")
Test.assertEq(step(m, m.x + 5.0, m.t + 2000).vx, 0.0, "a sample older than 1 s restarts the measurement")

-- Offsets: (0, 0, 0) is the ped itself, z is up.
Test.setLocalPlayerPos(10.0, 20.0, 30.0)
local up = Test.callClientExport("americasm-compat-fivem", "GetOffsetFromEntityInWorldCoords", -1, 0.0, 0.0, 2.0)
Test.assert(math.abs(up.x - 10.0) < 1e-3 and math.abs(up.y - 20.0) < 1e-3 and math.abs(up.z - 32.0) < 1e-3, "offset z is straight up")
local fwd = Test.callClientExport("americasm-compat-fivem", "GetEntityForwardVector", -1)
Test.assert(math.abs(math.sqrt(fwd.x * fwd.x + fwd.y * fwd.y) - 1.0) < 1e-3 and fwd.z == 0.0, "the forward vector is a flat unit vector")
local ahead = Test.callClientExport("americasm-compat-fivem", "GetOffsetFromEntityInWorldCoords", -1, 0.0, 3.0, 0.0)
Test.assert(math.abs(ahead.x - (10.0 + fwd.x * 3.0)) < 1e-3 and math.abs(ahead.y - (20.0 + fwd.y * 3.0)) < 1e-3, "offset y is along the forward vector")

-- Weapons: the game's own hash matches exactly; legacy WEAPON_* names match an owned weapon of
-- the same kind; unknown or missing kinds match nothing.
local owned = {
    { hash = 0xDEAD0001, group = "pistol", label = "", held = false },
    { hash = 0xDEAD0002, group = "rifle", label = "", held = true },
    { hash = 0xDEAD0003, group = "gadget", label = "Fishing rod", held = false },
}
local function find(hash)
    local w = Test.callClientExport("americasm-compat-fivem", "FindOwnedWeapon", owned, hash)
    return w and w.hash or nil
end
Test.assertEq(find(0xDEAD0002), 0xDEAD0002, "the game's own hash finds its weapon")
Test.assertEq(find("WEAPON_PISTOL"), 0xDEAD0001, "WEAPON_PISTOL finds the owned pistol")
Test.assertEq(find("weapon_carbinerifle"), 0xDEAD0002, "legacy names are case-insensitive and match by kind")
Test.assertEq(find(GetHashKey and GetHashKey("WEAPON_ASSAULTRIFLE") or "WEAPON_ASSAULTRIFLE"), 0xDEAD0002, "a legacy hash (signed) matches like its name")
Test.assertEq(find("WEAPON_PUMPSHOTGUN"), nil, "a kind the player does not own matches nothing")
Test.assertEq(find("WEAPON_DOES_NOT_EXIST"), nil, "an unknown name matches nothing")
Test.assertEq(find(0), nil, "hash 0 matches nothing")
Test.assertEq(Test.callClientExport("americasm-compat-fivem", "WeaponGroupArmedFlags", "melee"), 1, "melee is IsPedArmed flag 1")
Test.assertEq(Test.callClientExport("americasm-compat-fivem", "WeaponGroupArmedFlags", "thrown"), 2, "thrown is flag 2")
Test.assertEq(Test.callClientExport("americasm-compat-fivem", "WeaponGroupArmedFlags", "rifle"), 4, "guns are flag 4")
Test.assertEq(Test.callClientExport("americasm-compat-fivem", "WeaponGroupArmedFlags", "gadget"), 0, "gadgets do not arm the ped")

-- Vehicles: a handle is the network ID with bit 30 set; seats count from -1 (driver).
local function client(name, ...)
    return Test.callClientExport("americasm-compat-fivem", name, ...)
end
local CAR = 0x40000000 | 7
Test.assertEq(client("NetToVeh", 7), CAR, "NetToVeh sets bit 30")
Test.assertEq(client("VehToNet", CAR), 7, "VehToNet clears it again")
Test.assertEq(client("VehToNet", 7), 0, "a ped handle is not a vehicle")
Test.assertEq(client("NetToVeh", 0), 0, "network ID 0 has no vehicle")

local list = {
    { netId = 7, model = 111, x = 10.0, y = 0.0, z = 0.0, heading = 90.0, vx = 3.0, vy = 4.0, vz = 0.0, seats = { [0] = 3, [2] = 5 } },
    { netId = 3, model = 222, x = 50.0, y = 0.0, z = 0.0, heading = 0.0, vx = 0.0, vy = 0.0, vz = 0.0, seats = {} },
}
Test.assertEq(client("FindVehicle", list, CAR).model, 111, "FindVehicle looks the handle up")
Test.assertEq(client("FindVehicle", list, 7), nil, "FindVehicle ignores ped handles")
local car = client("VehicleOfPlayer", list, 5)
Test.assert(car ~= nil and car.netId == 7, "a passenger is found in their car")
Test.assertEq(client("ClosestVehicle", list, 0.0, 0.0, 0.0, 100.0, nil), CAR, "the nearest car wins")
Test.assertEq(client("ClosestVehicle", list, 0.0, 0.0, 0.0, 5.0, nil), 0, "nothing inside the radius gives 0")
Test.assertEq(client("ClosestVehicle", list, 0.0, 0.0, 0.0, 100.0, 222), 0x40000000 | 3, "a model filter skips other models")

-- The same answers through the host's vehicle list (the local player is Alice, server ID 3).
Test.setVehicles(list)
Test.assertEq(client("GetVehiclePedIsIn", -1, false), CAR, "the local ped drives car 7")
Test.assertEq(client("GetPedInVehicleSeat", CAR, -1), 3, "seat -1 is the driver")
Test.assertEq(client("GetPedInVehicleSeat", CAR, 1), 5, "seat 1 is the second passenger")
Test.assertEq(client("GetPedInVehicleSeat", CAR, 0), 0, "an empty seat gives 0")
local at = client("GetEntityCoordsVec", CAR)
Test.assert(at.x == 10.0 and at.y == 0.0, "GetEntityCoords reads the car's position")
Test.assertEq(client("GetClosestVehicle", 45.0, 0.0, 0.0, 10.0, 0, 70), 0x40000000 | 3, "GetClosestVehicle searches the host list")
Test.assertEq(client("NetworkIdOf", CAR), 7, "a car's network ID")
Test.assertEq(client("EntityOfNetworkId", 3), 3, "a number that is also a player resolves to the ped")
Test.assertEq(client("HasControlOf", CAR), true, "the driver controls the car")
Test.assertEq(client("HasControlOf", 0x40000000 | 3), false, "nobody controls an empty car here")
Test.setVehicles({})
Test.assertEq(client("GetVehiclePedIsIn", -1, false), 0, "out of the car")
Test.assertEq(client("GetVehiclePedIsIn", -1, true), 0, "the last car is gone too")
