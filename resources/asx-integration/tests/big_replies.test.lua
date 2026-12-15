-- Replies and asx: events bigger than one engine event arrive whole; small ones are untouched.
local function pause(s)
    local t = os.clock()
    while os.clock() - t < s do end
end
Test.advanceTicks(20, 50)
Test.connectPlayer(1, "Big", "cta:00000000000000d1")

-- Small reply straight through the server callback: no parts marker.
local ok, small = Test.awaitCallback(1, "asx:integration:big", 2)
Test.assert(ok and small.rows and #small.rows == 2 and small.__asxParts == nil, "small reply is plain")
-- Big reply seen raw by the server path: a parts marker.
pause(0.3)
local ok2, raw = Test.awaitCallback(1, "asx:integration:big", 40)
Test.assert(ok2 and raw.__asxParts ~= nil and raw.n > 1, "big reply becomes parts: " .. tostring(raw and raw.n))

-- Through the client: the reply is put back together.
Test.triggerClientEvent("asx:integration:ask", 40)
Test.advanceTicks(40, 50)
local got = Test.callClientExport("asx-integration", "Received")
Test.assertEq(got.reply, 40, "client got all 40 rows")
Test.assertEq(got.replyCount, 120, "values intact")
-- The parts were pushed before the reply: the client asked the server for none of them. In the
-- game, part requests from every resource at once ran into the request limit.
Test.assertEq(got.fetches, 0, "no part had to be fetched")

-- A big asx: event, with a second argument.
Test.callServerExport("asx-integration", "PushBig", 1, 30)
Test.advanceTicks(40, 50)
got = Test.callClientExport("asx-integration", "Received")
Test.assertEq(got.pushed, 30, "event rows")
Test.assertEq(got.pushedLast, 'quote " and \\ ok', "strings with quotes survive")
Test.assertEq(got.extra, "after", "second argument kept")
-- In the game, pushed parts never reached the client; the client must fetch them instead.
Test.assertEq(got.pushedParts, 0, "no parts pushed as events")

-- Part requests as the wire may deliver them: a float id, a text index. Each part, encoded with
-- the reply's request id and flag the way the server sends it, stays well under 900 bytes.
pause(0.3)
local _, marker = Test.awaitCallback(1, "asx:integration:big", 40)
local id = marker.__asxParts
for i = 1, marker.n do
    pause(0.1)
    local okp, part = Test.awaitCallback(1, "asx:wire:asx-integration", id + 0.0, tostring(i))
    Test.assert(okp and type(part) == "table" and part.__asxWireError == nil, ("part %d by float id and text index: %s"):format(i, tostring(part and part.__asxWireError)))
    local size = 1 + 9 + 2 + Test.callServerExport("asx-integration", "WireSize", part)
    Test.assert(size <= 640, ("part %d is %d bytes on the wire"):format(i, size))
end
-- Wrong requests say why instead of answering nothing.
pause(0.3)
local _, bad = Test.awaitCallback(1, "asx:wire:asx-integration", id, marker.n + 1)
Test.assert(type(bad) == "table" and bad.__asxWireError ~= nil, "a missing part is explained")
pause(0.3)
_, bad = Test.awaitCallback(1, "asx:wire:asx-integration", 999999, 1)
Test.assert(type(bad) == "table" and bad.__asxWireError ~= nil, "an unknown reply is explained")
