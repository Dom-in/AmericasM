-- Headless checks for the weapon wheel (`americasm-cli test resources/americasm-weaponwheel`).

Test.connectPlayer(3, "Wheel Tester")
Test.advanceTicks(2)

Test.assert(Test.callClientExport("americasm-weaponwheel", "IsKeyWheelEnabled") == false, "Tab is left to the game unless the server hides its wheel")

local entries = Test.callClientExport("americasm-weaponwheel", "GetEntries")
Test.assert(type(entries) == "table", "entries are a list")
Test.assert(#entries <= 12, "the wheel holds at most twelve entries")
local ids = {}
for _, e in ipairs(entries) do
    Test.assert(type(e.id) == "string" and type(e.label) == "string" and type(e.hash) == "number", "entry fields")
    Test.assert(ids[e.id] == nil, "entry ids are unique")
    ids[e.id] = true
end

Test.assert(Test.callClientExport("americasm-weaponwheel", "OpenWheel") == true, "wheel opens")
-- Before the NUI page acknowledges `ready` + `rendered`, focus must NOT be captured (no invisible focused wheel).
Test.assert(Test.callClientExport("americasm-weaponwheel", "IsWheelFocused") == false, "no focus before rendered ack")
Test.assert(Test.callClientExport("americasm-weaponwheel", "IsWheelRendered") == false, "not rendered before ack")
-- Timeout releases any unacknowledged open cleanly.
Test.assert(Test.callClientExport("americasm-weaponwheel", "TickTimeout", 1000000) == true, "timeout closes unrendered open")
Test.assert(Test.callClientExport("americasm-weaponwheel", "IsWheelOpen") == false, "wheel closed after timeout")
Test.assert(Test.callClientExport("americasm-weaponwheel", "IsWheelFocused") == false, "focus clear after timeout")

Test.assert(Test.callClientExport("americasm-weaponwheel", "CloseWheel") == true, "wheel closes")
Test.assert(Test.callClientExport("americasm-weaponwheel", "SelectById", "no-such-entry") == false, "unknown entry refused")

local trace = Test.callClientExport("americasm-weaponwheel", "GetTrace")
Test.assert(type(trace) == "table" and #trace >= 3, "lifecycle trace recorded")
local sawInput, sawBuffered, sawTimeout = false, false, false
for _, ev in ipairs(trace) do
    if ev.event == "input_open" then sawInput = true end
    if ev.event == "open_buffered" then sawBuffered = true end
    if ev.event == "timeout_close" then sawTimeout = true end
end
Test.assert(sawInput and sawBuffered and sawTimeout, "trace includes input_open, open_buffered, and timeout_close")
