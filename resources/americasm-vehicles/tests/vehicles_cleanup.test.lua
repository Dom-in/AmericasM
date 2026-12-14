-- Regression test for americasm-vehicles: client onResourceStop clears knownVehicles cache.

Test.connectPlayer(1, "VehStopTester")
Test.advanceTicks(1)

Test.triggerClientEvent("cta:vehicles:spawned", { net_id = 77, model = "sultan", label = "Sultan" })
Test.advanceTicks(1)
Test.assertEq(Test.callClientExport("americasm-vehicles", "getKnownVehicleCount"), 1, "vehicle tracked on client")

Test.triggerClientEvent("onResourceStop", "americasm-vehicles")
Test.advanceTicks(1)
Test.assertEq(Test.callClientExport("americasm-vehicles", "getKnownVehicleCount"), 0, "onResourceStop clears knownVehicles")
