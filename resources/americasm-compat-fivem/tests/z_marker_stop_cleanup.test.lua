-- Regression test for americasm-compat-fivem: onResourceStop removes drawn markers immediately.

Test.connectPlayer(1, "CompatStopTester")
Test.advanceTicks(1)

Test.callClientExport("americasm-compat-fivem", "DrawMarker", 1, 12.0, 22.0, 32.0,
    0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 1.5, 1.5, 1.0, 255, 0, 0, 200)
Test.assertEq(Test.callClientExport("americasm-compat-fivem", "DrawnMarkerCount"), 1, "marker registered")

Test.triggerClientEvent("onResourceStop", "americasm-compat-fivem")
Test.advanceTicks(1)
Test.assertEq(Test.callClientExport("americasm-compat-fivem", "DrawnMarkerCount"), 0, "onResourceStop removes all drawn markers")
