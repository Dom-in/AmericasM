-- asx-integration cross-resource edge cases: wrong arg types, unloaded player,
-- disconnect mid-flow, callback wire/rate limits, and cross-resource money+item conservation.
local function core(name, ...)
    local r = Test.callServerExport("asx-core", name, ...)
    if type(r) == "table" and type(r.ok) == "boolean" then
        return r.ok, r.ok and r.value or r.error
    end
    return r
end
local function inv(name, ...)
    local r = Test.callServerExport("asx-inventory", name, ...)
    if type(r) == "table" and type(r.ok) == "boolean" then
        return r.ok, r.ok and r.value or r.error
    end
    return r
end

Test.advanceTicks(5, 50)
Test.connectPlayer(80, "IntEdge", "cta:0000000000000n80")
Test.connectPlayer(81, "IntUnloaded", "cta:0000000000000n81")
Test.advanceTicks(1, 50)

local okC, cid80 = core("CreateCharacter", 80, { firstname = "Int", lastname = "Edge", dob = "1990-06-06", sex = "m", height = 178, slot = 1 })
Test.assert(okC and core("LoadCharacter", 80, cid80) == true, "player 80 loaded")
Test.advanceTicks(1, 50)

-- 1. Unloaded player (81) across integration exports.
local e1 = Test.callServerExport("asx-integration", "EsxItems", 81)
Test.assert(type(e1) == "table" and e1.error == "no player", "EsxItems refuses unloaded player")
local e2 = Test.callServerExport("asx-integration", "EsxMore", 81)
Test.assert(type(e2) == "table" and e2.error == "no player", "EsxMore refuses unloaded player")

-- 2. Wrong argument types on integration exports and big callback.
Test.assert(Test.callServerExport("asx-integration", "EsxItems", nil).error == "no player", "EsxItems nil")
Test.assert(Test.callServerExport("asx-integration", "EsxItems", "abc").error == "no player", "EsxItems string")
Test.assert(Test.callServerExport("asx-integration", "EsxItems", 1.5).error == "no player", "EsxItems float")
Test.assert(Test.callServerExport("asx-integration", "EsxMore", nil).error == "no player", "EsxMore nil")
Test.assert(Test.callServerExport("asx-integration", "EsxMore", -1).error == "no player", "EsxMore negative")
Test.assertEq(Test.callServerExport("asx-integration", "DbItemCount", "player:NOSUCH", "bread"), 0, "DbItemCount unknown inv")
Test.assert(Test.callServerExport("asx-integration", "WireSize", nil) == 1, "WireSize nil")
Test.assert(Test.callServerExport("asx-integration", "WireSize", 123) == 9, "WireSize number")
local okBig, bigRes = Test.awaitCallback(80, "asx:integration:big", "not_a_number")
Test.assert(okBig == true and type(bigRes) == "table" and bigRes.ok == true and #bigRes.rows == 0, "big callback handles string arg safely")
Test.advanceTicks(1, 50)

-- 3. Cross-resource conservation across inventory + core + billing + disconnect.
local pockets80 = inv("PlayerInventoryId", 80)
local cash0 = core("GetMoney", 80, "cash")
Test.assert(inv("BuyItem", 80, "water", 3, 60, "cash", "cross-check") == true, "bought 3 water for $60")
Test.assertEq(core("GetMoney", 80, "cash"), cash0 - 60, "cash debited")
Test.assertEq(inv("GetItemCount", pockets80, "water"), 3, "water in memory")
Test.assertEq(Test.callServerExport("asx-integration", "DbItemCount", pockets80, "water"), 3, "water in DB matches memory")

-- Failed buy (overdraft) must conserve both cash and DB item count.
Test.assert(inv("BuyItem", 80, "water", 1, cash0 * 10, "cash", "overdraft") == false, "overdraft refused")
Test.assertEq(core("GetMoney", 80, "cash"), cash0 - 60, "cash unchanged after overdraft")
Test.assertEq(Test.callServerExport("asx-integration", "DbItemCount", pockets80, "water"), 3, "DB water unchanged after overdraft")

-- Disconnect mid-session: Drop export fires playerDropped, unloads cleanly, DB & memory match on reload.
Test.callServerExport("asx-integration", "Drop", 80)
Test.advanceTicks(2, 50)
Test.assertEq(core("IsPlayerLoaded", 80), false, "80 unloaded on Drop")
Test.assert(Test.callServerExport("asx-integration", "EsxItems", 80).error == "no player", "EsxItems refused after Drop")
Test.assert(core("LoadCharacter", 80, cid80) == true, "80 reloaded")
Test.advanceTicks(2, 50)
Test.assertEq(core("GetMoney", 80, "cash"), cash0 - 60, "cash conserved across Drop")
Test.assertEq(Test.callServerExport("asx-integration", "DbItemCount", pockets80, "water"), 3, "DB water conserved across Drop")
Test.assertEq(inv("GetItemCount", pockets80, "water"), 3, "memory water conserved across Drop")
