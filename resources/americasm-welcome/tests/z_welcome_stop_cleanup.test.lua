-- Regression test for americasm-welcome: onResourceStop closes open welcome card and releases focus.

Test.connectPlayer(1, "WelcomeStopTester")
Test.advanceTicks(1)

Test.callServerExport("americasm-welcome", "ShowWelcome", 1)
Test.advanceTicks(2)
Test.assertEq(Test.callClientExport("americasm-welcome", "IsOpen"), true, "welcome card opens")

Test.triggerClientEvent("onResourceStop", "americasm-welcome")
Test.advanceTicks(1)
Test.assertEq(Test.callClientExport("americasm-welcome", "IsOpen"), false, "onResourceStop closes welcome card")
