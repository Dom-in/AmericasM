-- Regression test for americasm-inventory: item add/remove/weight/drop + onResourceStop clears client drop targets.

Test.connectPlayer(1, "InvTester")
Test.advanceTicks(2)

local a = Test.callServerExport("americasm-inventory", "AddItem", 1, "water_bottle", 2)
Test.assert(type(a) == "table" and a.ok == true and a.count == 2, "AddItem succeeds")
Test.assertEq(Test.callServerExport("americasm-inventory", "HasItem", 1, "water_bottle", 2), true, "HasItem true")

-- Spawn a client drop target and verify onResourceStop cleans it up.
Test.triggerClientEvent("cta:inventory:dropSpawned", { id = 42, itemId = "water_bottle", label = "Water Bottle", qty = 1, x = 0, y = 0, z = 0 })
Test.advanceTicks(1)
Test.assertEq(Test.callClientExport("americasm-inventory", "GetActiveDropTargetCount"), 1, "drop target registered")

Test.triggerClientEvent("onResourceStop", "americasm-inventory")
Test.advanceTicks(1)
Test.assertEq(Test.callClientExport("americasm-inventory", "GetActiveDropTargetCount"), 0, "onResourceStop removes all drop targets")
