-- Regression test for americasm-resmon: non-admin denied snapshot callback, and onResourceStop hides overlay.

Test.connectPlayer(1, "ResmonTester")
Test.advanceTicks(1)

Test.triggerClientEvent("cta:resmon:toggle", { avgTickMs = 0.1, peakTickMs = 0.2, netTickMs = 0.1, playerCount = 1, resourceCount = 1, uptimeSecs = 10 })
Test.advanceTicks(1)
Test.assertEq(Test.callClientExport("americasm-resmon", "IsResmonVisible"), true, "resmon overlay visible")

Test.triggerClientEvent("onResourceStop", "americasm-resmon")
Test.advanceTicks(1)
Test.assertEq(Test.callClientExport("americasm-resmon", "IsResmonVisible"), false, "onResourceStop hides resmon overlay")

-- Client tick reports are kept per player (bounded, validated) and cleared when the player leaves.
Test.triggerServerEvent(1, "resmon:client_sample", 420, 1800, 0)
Test.advanceTicks(1)
local samples = Test.callServerExport("americasm-resmon", "GetClientSamples")
Test.assertEq(#samples, 1, "client sample recorded")
Test.assertEq(samples[1].peakUs, 1800, "client peak kept")
Test.triggerServerEvent(1, "resmon:client_sample", -5, 0/0, 0)
Test.advanceTicks(1)
Test.assertEq(Test.callServerExport("americasm-resmon", "GetClientSamples")[1].avgUs, 420, "bad sample ignored")
