-- Regression test for americasm-compat-framework: itemCount reads map-shaped { items = { [id] = count } }
-- returned by americasm-inventory:GetInventory (not only array-of-tables).

Test.connectPlayer(1, "CompatFwTester")
Test.advanceTicks(1)

local cnt = Test.callServerExport("americasm-compat-framework", "ExtractItemCount", {
    items = { water_bottle = 4, bandage = 2 },
    slots = 2,
}, "water_bottle")
Test.assertEq(cnt, 4, "ExtractItemCount must read americasm-inventory map-shaped items table")

local zeroCnt = Test.callServerExport("americasm-compat-framework", "ExtractItemCount", {
    items = { water_bottle = 4 },
}, "medkit")
Test.assertEq(zeroCnt, 0, "missing item returns 0")
