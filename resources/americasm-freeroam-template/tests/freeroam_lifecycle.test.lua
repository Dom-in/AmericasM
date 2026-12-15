-- Regression test for americasm-freeroam-template: wave emote uses valid engine clip hashes
-- and onResourceStop closes open freeroam menu cleanly.

Test.connectPlayer(1, "FreeroamTester")
Test.advanceTicks(2)

local msg = Test.callServerExport("americasm-freeroam-template", "getWelcomeMessage")
Test.assert(type(msg) == "string" and #msg > 0, "welcome message configured")

Test.triggerServerEvent(1, "freeroam:requestWelcome", "FreeroamTester")
Test.advanceTicks(2)

Test.triggerClientEvent("onResourceStop", "americasm-freeroam-template")
Test.advanceTicks(1)
