-- B10 regression tests: authoritative pending-respawn signaling across freeroam and RP modes,
-- monotonic recovery generation gating, and resource-stop cancellation.

Test.connectPlayer(1, "Alice")

-- 1. Freeroam mode (rpDownedStateEnabled = false): death must signal authoritative pending recovery
--    to the client WITHOUT enabling RP downed state.
Test.callServerExport("americasm-death-respawn", "SetRpDownedEnabled", false)
local m1 = Test.callServerExport("americasm-death-respawn", "MarkDowned", 1, -5340.0, 3495.0, 66.8)
Test.assert(type(m1) == "table" and m1.ok == true, "MarkDowned in freeroam mode must succeed")

Test.assertEq(
    Test.callServerExport("americasm-death-respawn", "IsDowned", 1),
    false,
    "freeroam death must not enter RP downed state"
)
Test.assertEq(
    Test.callServerExport("americasm-death-respawn", "IsRecoveryPending", 1),
    true,
    "server must report recovery pending during freeroam respawn delay"
)
local gen1 = Test.callServerExport("americasm-death-respawn", "GetRecoveryGeneration", 1)
Test.assert(type(gen1) == "number" and gen1 >= 1, "freeroam death must allocate recovery generation >= 1")

Test.assertEq(
    Test.callClientExport("americasm-death-respawn", "IsRespawnPending"),
    true,
    "client must receive authoritative pending-respawn signal in freeroam mode"
)
Test.assertEq(
    Test.callClientExport("americasm-death-respawn", "GetRecoveryGeneration"),
    gen1,
    "client must track the authoritative recovery generation"
)

-- Stale cancellation from an older generation must be ignored.
Test.triggerClientEvent("cta:death:respawnCancelled", { generation = gen1 - 1 })
Test.assertEq(
    Test.callClientExport("americasm-death-respawn", "IsRespawnPending"),
    true,
    "stale older-generation cancel must not clear active pending recovery"
)

-- After the freeroam respawn delay elapses (default 3000 ms), hospital respawn completes and clears pending state.
Test.advanceTicks(70, 50)
Test.assertEq(
    Test.callServerExport("americasm-death-respawn", "IsRecoveryPending", 1),
    false,
    "server recovery pending must clear once hospital respawn executes"
)
Test.assertEq(
    Test.callClientExport("americasm-death-respawn", "IsRespawnPending"),
    false,
    "client pending recovery must clear after hospital respawn"
)
local hosp = Test.callClientExport("americasm-death-respawn", "GetLastHospital")
Test.assert(type(hosp) == "table" and hosp.hospitalId ~= nil, "client must record hospital respawn destination")

-- 2. RP downed mode (rpDownedStateEnabled = true): recovery pending + downed both active, generation advances.
Test.callServerExport("americasm-death-respawn", "SetRpDownedEnabled", true)
local m2 = Test.callServerExport("americasm-death-respawn", "MarkDowned", 1, -5340.0, 3495.0, 66.8)
Test.assert(type(m2) == "table" and m2.ok == true, "MarkDowned in RP mode must succeed")

local gen2 = Test.callServerExport("americasm-death-respawn", "GetRecoveryGeneration", 1)
Test.assert(type(gen2) == "number" and gen2 > gen1, "subsequent death must advance recovery generation")
Test.assertEq(Test.callServerExport("americasm-death-respawn", "IsDowned", 1), true, "RP death marks downed")
Test.assertEq(
    Test.callServerExport("americasm-death-respawn", "IsRecoveryPending", 1),
    true,
    "RP death marks recovery pending"
)
Test.assertEq(
    Test.callClientExport("americasm-death-respawn", "IsRespawnPending"),
    true,
    "client tracks recovery pending during RP downed state"
)
Test.assertEq(
    Test.callClientExport("americasm-death-respawn", "IsLocalDowned"),
    true,
    "client tracks local downed state in RP mode"
)

local rev = Test.callServerExport("americasm-death-respawn", "RevivePlayer", 0, 1)
Test.assert(type(rev) == "table" and rev.ok == true, "console EMS revive must succeed")
Test.assertEq(Test.callServerExport("americasm-death-respawn", "IsRecoveryPending", 1), false, "revive clears server pending")
Test.assertEq(Test.callClientExport("americasm-death-respawn", "IsRespawnPending"), false, "revive clears client pending")

-- 3. Cancellation with current generation releases client pending state (as emitted on resource stop).
Test.callServerExport("americasm-death-respawn", "SetRpDownedEnabled", false)
local m3 = Test.callServerExport("americasm-death-respawn", "MarkDowned", 1, -5340.0, 3495.0, 66.8)
Test.assert(type(m3) == "table" and m3.ok == true, "MarkDowned before cancel must succeed")
local gen3 = Test.callServerExport("americasm-death-respawn", "GetRecoveryGeneration", 1)
Test.assert(type(gen3) == "number" and gen3 > gen2, "third death must advance recovery generation")
Test.assertEq(Test.callClientExport("americasm-death-respawn", "IsRespawnPending"), true, "pending set before cancel")
Test.triggerClientEvent("cta:death:respawnCancelled", { generation = gen3 })
Test.assertEq(
    Test.callClientExport("americasm-death-respawn", "IsRespawnPending"),
    false,
    "current-generation cancel must release client pending recovery so fallback can run"
)
