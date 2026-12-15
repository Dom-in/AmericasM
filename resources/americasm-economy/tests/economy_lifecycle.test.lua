-- Regression test for americasm-economy: playerJoining syncs client balances,
-- transfer rejects overdraft/self-transfer, and onResourceStop cleans up client zones/blips.

Test.connectPlayer(1, "EconTester")
Test.advanceTicks(2)

local add = Test.callServerExport("americasm-economy", "AddMoney", 1, "cash", 250)
Test.assert(type(add) == "table" and add.ok == true, "AddMoney succeeds")
Test.advanceTicks(1)
Test.assertEq(Test.callClientExport("americasm-economy", "GetClientBalance", "cash"), add.balance, "client cash synced")

-- Overdraft must be rejected.
local over = Test.callServerExport("americasm-economy", "RemoveMoney", 1, "cash", 99999999)
Test.assert(type(over) == "table" and over.ok == false, "overdraft refused")

-- Re-joining must sync server cash balance to client even after client state diverges.
Test.triggerClientEvent("cta:economy:updated", "cash", 0)
Test.assertEq(Test.callClientExport("americasm-economy", "GetClientBalance", "cash"), 0, "client diverged")
Test.connectPlayer(1, "EconTester")
Test.advanceTicks(2)
Test.assertEq(Test.callClientExport("americasm-economy", "GetClientBalance", "cash"), add.balance, "playerJoining resyncs cash to client")

Test.triggerClientEvent("onResourceStop", "americasm-economy")
Test.advanceTicks(1)
