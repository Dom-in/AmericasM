-- Phone call state machine of americasm-voice-ui: ring, answer, hang up, busy line, reject.

Test.triggerServerEvent(0, "onResourceStart", "americasm-voice-ui")
Test.connectPlayer(1, "Caller")
Test.connectPlayer(2, "Callee")
Test.connectPlayer(3, "Other")
Test.advanceTicks(2)

local function call(pid)
    return Test.callServerExport("americasm-voice-ui", "GetCall", pid)
end

Test.assertEq(call(1).state, "idle", "no call at start")

local bad = Test.callServerExport("americasm-voice-ui", "StartCall", 1, 1)
Test.assertEq(bad.ok, false, "cannot call yourself")

local r = Test.callServerExport("americasm-voice-ui", "StartCall", 1, 2)
Test.assertEq(r.ok, true, "call starts")
Test.assertEq(call(1).state, "ringing", "caller rings")
Test.assertEq(call(1).outgoing, true, "caller side is outgoing")
Test.assertEq(call(2).state, "ringing", "callee rings")
Test.assertEq(call(2).outgoing, false, "callee side is incoming")

local busy = Test.callServerExport("americasm-voice-ui", "StartCall", 3, 2)
Test.assertEq(busy.ok, false, "busy line refused")

local notMine = Test.callServerExport("americasm-voice-ui", "AcceptCall", 1)
Test.assertEq(notMine.ok, false, "caller cannot answer its own call")

local acc = Test.callServerExport("americasm-voice-ui", "AcceptCall", 2)
Test.assertEq(acc.ok, true, "callee answers")
Test.assertEq(call(1).state, "active", "caller connected")
Test.assertEq(call(2).state, "active", "callee connected")
Test.assertEq(call(1).peer, 2, "caller peer")
Test.assertEq(call(2).peer, 1, "callee peer")

local hang = Test.callServerExport("americasm-voice-ui", "EndCall", 2)
Test.assertEq(hang.ok, true, "callee hangs up")
Test.assertEq(call(1).state, "idle", "hang up ends caller side")
Test.assertEq(call(2).state, "idle", "hang up ends callee side")

-- Rejecting a ringing call ends it for the caller. (A player leaving is checked by the
-- server's voice router tests: this harness only sends lifecycle events as network events.)
Test.callServerExport("americasm-voice-ui", "StartCall", 3, 1)
Test.callServerExport("americasm-voice-ui", "EndCall", 1)
Test.assertEq(call(3).state, "idle", "rejected call ends for caller")

-- Players can drive calls with net events too.
Test.triggerServerEvent(1, "cta:voice:callStart", 2)
Test.triggerServerEvent(2, "cta:voice:callAnswer")
Test.advanceTicks(1)
Test.assertEq(call(1).state, "active", "net-event call connected")
Test.triggerServerEvent(1, "cta:voice:callHangup")
Test.advanceTicks(1)
Test.assertEq(call(2).state, "idle", "net-event hang up")
