-- Requests from several players in one server tick share asx-core's 8 database calls. When they
-- run out, a request must be refused as retryable with nothing half-done, and work next tick.
Test.advanceTicks(30, 50)
local players = { 3, 4, 5, 6 }
for _, src in ipairs(players) do
    Test.connectPlayer(src, "Rush" .. src, ("cta:00000000000000%02x"):format(src))
end

local refused = 0
local function retry(src, name, check, ...)
    for _ = 1, 4 do
        local okc, res = Test.awaitCallback(src, name, ...)
        Test.assert(okc, name .. " did not raise: " .. tostring(res))
        if check(res) then
            return res
        end
        refused = refused + 1
        Test.advanceTicks(1, 50)
    end
    Test.assert(false, name .. " still refused after retries")
end

-- No tick passes between players, so later ones hit an exhausted budget.
for i, src in ipairs(players) do
    retry(src, "asx:multichar:list", function(r)
        if r.error then
            Test.assertEq(r.error, "your characters could not be loaded", "list refusal is clean")
            return false
        end
        return true
    end)
end
for i, src in ipairs(players) do
    retry(src, "asx:identity:create", function(r)
        if not r.ok then
            Test.assertEq(r.error, "busy", "create refusal is retryable")
        end
        return r.ok
    end, { firstname = "Cal", lastname = "Ray", dob = "1985-05-05", sex = "m", height = 180, slot = 1 })
end
for i, src in ipairs(players) do
    retry(src, "asx:identity:spawn", function(r)
        if not r.ok then
            Test.assertEq(r.error, "busy", "spawn refusal is retryable")
            Test.assert(Test.callServerExport("asx-core", "IsPlayerLoaded", src) ~= true, "nothing loaded by a refused spawn")
        end
        return r.ok
    end, "nowhere")
    Test.assertEq(Test.callServerExport("asx-core", "GetPlayerData", src).firstname, "Cal", "loaded the new character")
end
Test.assert(refused > 0, "the budget ran out at least once (otherwise this test proves nothing)")
