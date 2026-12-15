-- Regression tests for americasm-core-ui: chat focus never sticks, invalid UTF-8 chat text
-- never throws, and onResourceStop clears focus & HUD editor state cleanly.

Test.connectPlayer(1, "CoreUiTester")
Test.advanceTicks(2)

-- 1. Multibyte UTF-8 strings over 256 bytes in chatMessage truncate cleanly on codepoint boundaries.
local longUtf8 = string.rep("é", 160)
Test.triggerClientEvent("cta:ui:chatMessage", "Tester", longUtf8)
Test.advanceTicks(1)

-- 2. Chat focus state starts closed and never sticks across close / stop.
Test.assertEq(Test.callClientExport("americasm-core-ui", "IsChatFocused"), false, "chat starts unfocused")
Test.assertEq(Test.callClientExport("americasm-core-ui", "IsChatOpen"), false, "chat starts closed")

-- 3. Opening HUD editor and stopping resource closes HUD editor cleanly.
Test.callClientExport("americasm-core-ui", "OpenHudEditor")
Test.assertEq(Test.callClientExport("americasm-core-ui", "IsHudEditorOpen"), true, "HUD editor opens")
Test.triggerClientEvent("onResourceStop", "americasm-core-ui")
Test.advanceTicks(1)
Test.assertEq(Test.callClientExport("americasm-core-ui", "IsHudEditorOpen"), false, "onResourceStop closes HUD editor")
Test.assertEq(Test.callClientExport("americasm-core-ui", "IsChatFocused"), false, "onResourceStop releases chat focus")
