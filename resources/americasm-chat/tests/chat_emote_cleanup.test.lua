-- Regression tests for americasm-chat: emote cancel on move/combat/vehicle/stop,
-- and clean proximity/history handling.

Test.connectPlayer(1, "ChatTester")
Test.setLocalPlayerPos(5.0, 5.0, 10.0)
Test.advanceTicks(2)

-- Play emote via server -> client event, then move > 0.35m -> must cancel.
Test.triggerClientEvent("cta:chat:playEmote", "sit", "0x3E9DFD22", "0xF3AB09F8", 0)
Test.advanceTicks(1)
Test.assertEq(Test.callClientExport("americasm-chat", "isEmoteActive"), true, "chat emote becomes active")

Test.setLocalPlayerPos(7.0, 5.0, 10.0)
Test.advanceTicks(6, 50)
Test.assertEq(Test.callClientExport("americasm-chat", "isEmoteActive"), false, "moving cancels chat emote")

-- onResourceStop must stop any active emote cleanly.
Test.triggerClientEvent("cta:chat:playEmote", "wave", "0xD90B970A", "0xC6E5A1DB", 0x208000)
Test.advanceTicks(1)
Test.assertEq(Test.callClientExport("americasm-chat", "isEmoteActive"), true, "wave active before stop")
Test.triggerClientEvent("onResourceStop", "americasm-chat")
Test.advanceTicks(1)
Test.assertEq(Test.callClientExport("americasm-chat", "isEmoteActive"), false, "onResourceStop cancels chat emote")
