-- Regression tests for americasm-death-respawn: server/client timer parity, early respawn resync,
-- and clean onResourceStop cleanup on client.

Test.connectPlayer(1, "TimerTester")
Test.callServerExport("americasm-death-respawn", "SetRpDownedEnabled", true)

local m = Test.callServerExport("americasm-death-respawn", "MarkDowned", 1, -5330.0, 3440.0, 67.0)
Test.assert(type(m) == "table" and m.ok == true, "MarkDowned must succeed")
Test.advanceTicks(1, 50)

-- Server and client must agree on remaining respawn seconds right after downing.
local srvTimers = Test.callServerExport("americasm-death-respawn", "GetDownedTimers", 1)
Test.assert(type(srvTimers) == "table" and srvTimers.respawnSecsLeft > 0, "server exposes downed timers")
local cliLeft = Test.callClientExport("americasm-death-respawn", "GetRespawnSecondsLeft")
Test.assert(type(cliLeft) == "number", "client exposes GetRespawnSecondsLeft")
Test.assert(
    math.abs(cliLeft - srvTimers.respawnSecsLeft) <= 1,
    "client and server respawn countdown must match within 1s (cli=" .. tostring(cliLeft) .. ", srv=" .. tostring(srvTimers.respawnSecsLeft) .. ")"
)

-- Attempting early respawn while timer active must be rejected and resync client timer.
Test.triggerServerEvent(1, "cta:death:requestRespawn")
Test.advanceTicks(1, 50)
Test.assertEq(Test.callServerExport("americasm-death-respawn", "IsDowned", 1), true, "early respawn must not clear downed state")
local cliAfterSync = Test.callClientExport("americasm-death-respawn", "GetRespawnSecondsLeft")
Test.assert(cliAfterSync > 0, "client respawn countdown stays > 0 after early respawn rejection")

-- Clean up via revive + onResourceStop.
local rev = Test.callServerExport("americasm-death-respawn", "RevivePlayer", 0, 1)
Test.assert(type(rev) == "table" and rev.ok == true, "revive succeeds")
Test.assertEq(Test.callClientExport("americasm-death-respawn", "GetRespawnSecondsLeft"), 0, "revive zeroes client countdown")
Test.triggerClientEvent("onResourceStop", "americasm-death-respawn")
Test.advanceTicks(1, 50)
