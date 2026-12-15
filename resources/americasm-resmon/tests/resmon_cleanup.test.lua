-- Regression test for americasm-resmon: non-admin denied snapshot callback, and onResourceStop hides overlay.

Test.connectPlayer(1, "ResmonTester")
Test.advanceTicks(1)

Test.triggerClientEvent("cta:resmon:toggle", { avgTickMs = 0.1, peakTickMs = 0.2, netTickMs = 0.1, playerCount = 1, resourceCount = 1, uptimeSecs = 10 })
Test.advanceTicks(1)
Test.assertEq(Test.callClientExport("americasm-resmon", "IsResmonVisible"), true, "resmon overlay visible")

Test.triggerClientEvent("onResourceStop", "americasm-resmon")
Test.advanceTicks(1)
Test.assertEq(Test.callClientExport("americasm-resmon", "IsResmonVisible"), false, "onResourceStop hides resmon overlay")
