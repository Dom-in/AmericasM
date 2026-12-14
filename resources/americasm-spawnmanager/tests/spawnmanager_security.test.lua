-- Regression test for americasm-spawnmanager: living player cannot abuse requestRespawn,
-- and pickSpawnPoint returns valid configured Harbor City coordinates.

Test.connectPlayer(1, "SpawnTester")
Test.advanceTicks(2)

local spawns = Test.callServerExport("americasm-spawnmanager", "getSpawnPoints")
Test.assert(type(spawns) == "table" and #spawns >= 1, "spawn points configured")

local sp = Test.callServerExport("americasm-spawnmanager", "pickSpawnPoint")
Test.assert(type(sp) == "table" and type(sp.x) == "number" and type(sp.y) == "number", "pickSpawnPoint returns coords")

-- Authoritative server respawn sets spawn:alive = true; living player requestRespawn must then be denied.
local issued = Test.callServerExport("americasm-spawnmanager", "requestRespawn", 1, spawns[1].id)
Test.assert(type(issued) == "table" and issued.id == spawns[1].id, "server export requestRespawn succeeds")
Test.advanceTicks(1)
local before = Test.callClientExport("americasm-spawnmanager", "getLastSpawn")
Test.assert(type(before) == "table" and before.reason == "export", "initial ServerRespawn directive received")

Test.triggerServerEvent(1, "cta:spawn:requestRespawn", spawns[1].id)
Test.advanceTicks(2)
local after = Test.callClientExport("americasm-spawnmanager", "getLastSpawn")
Test.assertEq(after.reason, "export", "living player cannot trigger respawn while alive")
