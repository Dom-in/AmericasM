-- Regression tests for americasm-garage: cannot spawn same car twice,
-- playerJoining syncs owned vehicles to client, and clean onResourceStop.

Test.connectPlayer(1, "GarageTester")
-- Place player at harbor_central garage (-5365.0, 3468.0, 66.8) and sync server roster cache.
Test.setLocalPlayerPos(-5365.0, 3468.0, 66.8)
Test.connectPlayer(2, "SyncHelper")
Test.advanceTicks(2)

local reg = Test.callServerExport("americasm-garage", "RegisterVehicle", 1, "sultan", "AM10001", "harbor_central")
Test.assert(type(reg) == "table" and reg.ok == true, "RegisterVehicle succeeds")

-- First spawn must succeed.
local sp1 = Test.callServerExport("americasm-garage", "SpawnVehicle", 1, "AM10001", "harbor_central")
Test.assert(type(sp1) == "table" and sp1.ok == true, "first SpawnVehicle succeeds")

-- Attempting to spawn the exact same car a second time MUST be refused.
local sp2 = Test.callServerExport("americasm-garage", "SpawnVehicle", 1, "AM10001", "harbor_central")
Test.assert(type(sp2) == "table" and sp2.ok == false, "duplicate SpawnVehicle for same plate must be refused")

-- Even via NetEvent, second spawn is refused and active count stays 1.
Test.triggerServerEvent(1, "cta:garage:spawn", "AM10001", "harbor_central")
Test.advanceTicks(2)
Test.assertEq(Test.callServerExport("americasm-garage", "IsVehicleSpawned", "AM10001"), true, "plate tracked as spawned")

-- Re-joining player receives their garage list on client.
Test.connectPlayer(1, "GarageTester")
Test.setLocalPlayerPos(-5365.0, 3468.0, 66.8)
Test.connectPlayer(2, "SyncHelper")
Test.advanceTicks(2)
local cached = Test.callClientExport("americasm-garage", "GetCachedGarageVehicles")
Test.assert(type(cached) == "table" and #cached == 1 and cached[1].plate == "AM10001", "playerJoining syncs owned vehicles to client")

-- Storing releases spawned tracking so the car can be spawned cleanly again later.
local st = Test.callServerExport("americasm-garage", "StoreVehicle", 1, "AM10001", "harbor_central")
Test.assert(type(st) == "table" and st.ok == true, "StoreVehicle succeeds")
Test.assertEq(Test.callServerExport("americasm-garage", "IsVehicleSpawned", "AM10001"), false, "stored plate no longer tracked as spawned")

-- Clean stop on client and server.
Test.triggerClientEvent("onResourceStop", "americasm-garage")
Test.advanceTicks(1)
