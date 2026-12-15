-- Regression test for americasm-shops: rejects purchase outside shop zone, and cleans up on resource stop.

Test.connectPlayer(1, "ShopTester")
Test.advanceTicks(2)

-- Player at (0,0,0) is outside all verified shop zones -> purchase must be refused.
local p = Test.callServerExport("americasm-shops", "purchaseItem", 1, "item_water", 1)
Test.assert(type(p) == "table" and p.ok == false, "purchase outside shop zone rejected")

-- Client openResult + onResourceStop clears activeShopZone.
Test.triggerClientEvent("cta:shops:openResult", { ok = true, zone_id = "test_shop", zone_name = "Test Shop", kind = "convenience" })
Test.advanceTicks(1)
Test.assert(Test.callClientExport("americasm-shops", "getActiveShopZone") ~= nil, "activeShopZone set on open")

Test.triggerClientEvent("onResourceStop", "americasm-shops")
Test.advanceTicks(1)
Test.assertEq(Test.callClientExport("americasm-shops", "getActiveShopZone"), nil, "onResourceStop clears activeShopZone")
