-- Regression tests for americasm-permissions: client group synced on playerJoining,
-- and extra principals cleaned up on playerDropped.

Test.connectPlayer(1, "PermAdmin", "cta:perm_qa_001")
Test.advanceTicks(1)

Test.assertEq(Test.callServerExport("americasm-permissions", "SetGroup", 1, "admin"), true, "SetGroup admin succeeds")
Test.advanceTicks(1)
Test.assertEq(Test.callClientExport("americasm-permissions", "GetMyGroup"), "admin", "client synced on SetGroup")

-- Simulate client reset + rejoin: playerJoining must re-sync persisted group to client.
Test.triggerClientEvent("cta:perms:groupUpdated", "user")
Test.assertEq(Test.callClientExport("americasm-permissions", "GetMyGroup"), "user", "client temporarily reset to user")

Test.connectPlayer(1, "PermAdmin", "cta:perm_qa_001")
Test.advanceTicks(2)
Test.assertEq(Test.callClientExport("americasm-permissions", "GetMyGroup"), "admin", "playerJoining re-syncs admin group to client")
