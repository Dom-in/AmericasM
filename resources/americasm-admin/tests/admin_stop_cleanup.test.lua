-- Regression test for americasm-admin: onResourceStop clears local freeze state.

Test.connectPlayer(1, "AdminStopTester")
Test.advanceTicks(1)

Test.triggerClientEvent("admin:freeze", true)
Test.advanceTicks(1)
Test.assertEq(Test.callClientExport("americasm-admin", "isPlayerFrozen"), true, "freeze event sets frozen state")

Test.triggerClientEvent("onResourceStop", "americasm-admin")
Test.advanceTicks(1)
Test.assertEq(Test.callClientExport("americasm-admin", "isPlayerFrozen"), false, "onResourceStop clears frozen state")
