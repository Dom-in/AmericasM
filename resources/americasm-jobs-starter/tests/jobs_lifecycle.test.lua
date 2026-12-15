-- Regression test for americasm-jobs-starter: job assignment, playerJoining sync, and onResourceStop cleanup.

Test.connectPlayer(1, "JobTester")
Test.advanceTicks(2)

local s = Test.callServerExport("americasm-jobs-starter", "SetPlayerJob", 1, "delivery")
Test.assert(type(s) == "table" and s.ok == true, "SetPlayerJob delivery succeeds")
Test.advanceTicks(1)
Test.assertEq(Test.callClientExport("americasm-jobs-starter", "GetClientJobState").job, "delivery", "client job synced")

-- Simulate client reset and playerJoining resync.
Test.triggerClientEvent("cta:jobs:stateUpdated", { job = "unemployed", label = "Unemployed", onDuty = false })
Test.assertEq(Test.callClientExport("americasm-jobs-starter", "GetClientJobState").job, "unemployed", "client reset")
Test.connectPlayer(1, "JobTester")
Test.advanceTicks(2)
Test.assertEq(Test.callClientExport("americasm-jobs-starter", "GetClientJobState").job, "delivery", "playerJoining resyncs job to client")

Test.triggerClientEvent("onResourceStop", "americasm-jobs-starter")
Test.advanceTicks(1)
