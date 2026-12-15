-- Regression tests for americasm-emotes: cancel on move, vehicle entry, combat/downed,
-- and onResourceStop cleanup (focus + active emote).

Test.connectPlayer(3, "EmoteCancelTester")
Test.setLocalPlayerPos(10.0, 20.0, 30.0)
Test.advanceTicks(2)

-- 1. Playing an emote marks it active, and moving > 0.35m cancels it automatically.
Test.assertEq(Test.callClientExport("americasm-emotes", "PlayEmoteById", "sit"), true, "sit emote starts")
Test.assertEq(Test.callClientExport("americasm-emotes", "IsEmotePlaying"), true, "emote is active after PlayEmoteById")

Test.setLocalPlayerPos(11.5, 20.0, 30.0)
Test.advanceTicks(6, 50)
Test.assertEq(Test.callClientExport("americasm-emotes", "IsEmotePlaying"), false, "moving cancels active emote")

-- 2. Entering combat / ragdoll / vehicle events cancel active emote immediately.
Test.assertEq(Test.callClientExport("americasm-emotes", "PlayEmoteById", "crossarms"), true, "crossarms starts")
Test.assertEq(Test.callClientExport("americasm-emotes", "IsEmotePlaying"), true, "crossarms active")
Test.triggerClientEvent("americasm:player:ragdoll", true)
Test.advanceTicks(1)
Test.assertEq(Test.callClientExport("americasm-emotes", "IsEmotePlaying"), false, "ragdoll cancels active emote")

Test.assertEq(Test.callClientExport("americasm-emotes", "PlayEmoteById", "dance"), true, "dance starts")
Test.triggerClientEvent("americasm:player:combat", true)
Test.advanceTicks(1)
Test.assertEq(Test.callClientExport("americasm-emotes", "IsEmotePlaying"), false, "combat cancels active emote")

Test.assertEq(Test.callClientExport("americasm-emotes", "PlayEmoteById", "wave"), true, "wave starts")
Test.triggerClientEvent("americasm:player:enteredVehicle", 1)
Test.advanceTicks(1)
Test.assertEq(Test.callClientExport("americasm-emotes", "IsEmotePlaying"), false, "vehicle entry cancels active emote")

-- 3. onResourceStop closes open wheel and stops any playing emote.
Test.assertEq(Test.callClientExport("americasm-emotes", "OpenWheel"), true, "wheel opens")
Test.assertEq(Test.callClientExport("americasm-emotes", "PlayEmoteById", "salute"), true, "salute starts")
Test.triggerClientEvent("onResourceStop", "americasm-emotes")
Test.advanceTicks(1)
Test.assertEq(Test.callClientExport("americasm-emotes", "IsWheelOpen"), false, "onResourceStop closes emote wheel")
Test.assertEq(Test.callClientExport("americasm-emotes", "IsEmotePlaying"), false, "onResourceStop stops active emote")
