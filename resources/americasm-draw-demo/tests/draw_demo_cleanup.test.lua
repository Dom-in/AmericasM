-- Regression test for americasm-draw-demo: onResourceStop cancels active demo cleanly and starts idle.

Test.connectPlayer(1, "DrawDemoTester")
Test.advanceTicks(2)

Test.assertEq(Test.callClientExport("americasm-draw-demo", "IsDemoRunning"), false, "demo starts idle")
Test.triggerClientEvent("onResourceStop", "americasm-draw-demo")
Test.advanceTicks(1)
Test.assertEq(Test.callClientExport("americasm-draw-demo", "IsDemoRunning"), false, "onResourceStop leaves demo idle")
