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

-- A big asx: event, with a second argument.
Test.callServerExport("asx-integration", "PushBig", 1, 30)
Test.advanceTicks(40, 50)
got = Test.callClientExport("asx-integration", "Received")
Test.assertEq(got.pushed, 30, "event rows")
Test.assertEq(got.pushedLast, 'quote " and \\ ok', "strings with quotes survive")
Test.assertEq(got.extra, "after", "second argument kept")
-- In the game, pushed parts never reached the client; the client must fetch them instead.
Test.assertEq(got.pushedParts, 0, "no parts pushed as events")
