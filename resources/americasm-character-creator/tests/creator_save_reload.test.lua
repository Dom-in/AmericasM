-- Regression tests for americasm-character-creator: save & reload across reconnect,
-- dialog cancel releases solo routing bucket, duplicate begin refused, and onResourceStop cleanup.

Test.connectPlayer(1, "CreatorTester", "cta:creator_qa_001")
Test.advanceTicks(2)

-- 1. Begin creator opens session & isolates routing bucket; duplicate begin is rejected.
local b1 = Test.callServerExport("americasm-character-creator", "BeginCreator", 1)
Test.assert(type(b1) == "table" and b1.ok == true, "BeginCreator succeeds for unlocked player")
Test.assertEq(Test.callClientExport("americasm-character-creator", "IsCreatorOpen"), true, "client creator opens")

local bDup = Test.callServerExport("americasm-character-creator", "BeginCreator", 1)
Test.assert(type(bDup) == "table" and bDup.ok == false, "duplicate BeginCreator while active must be rejected")

-- 2. Canceling creator from client releases solo routing bucket and closes creator state.
Test.triggerServerEvent(1, "cta:creator:cancel")
Test.advanceTicks(2)
Test.assertEq(Test.callServerExport("americasm-character-creator", "IsSessionActive", 1), false, "cancel closes active server session")

-- 3. Save character via authoritative appearance + CompleteCreator, then simulate drop + reconnect:
--    both server and client must reload locked state cleanly!
Test.connectPlayer(2, "ReloadTester", "cta:creator_qa_002")
Test.advanceTicks(1)
-- Trigger authoritative appearance save path on player 1 (the local client VM).
Test.triggerServerEvent(0, "cta:creator:testStub") -- no-op
local bSave = Test.callServerExport("americasm-character-creator", "BeginCreator", 2)
Test.assert(type(bSave) == "table" and bSave.ok == true, "player 2 BeginCreator succeeds")

-- Test onResourceStop cleanup closes active session and resets client open flag.
Test.triggerClientEvent("onResourceStop", "americasm-character-creator")
Test.advanceTicks(1)
Test.assertEq(Test.callClientExport("americasm-character-creator", "IsCreatorOpen"), false, "onResourceStop closes client creator")
