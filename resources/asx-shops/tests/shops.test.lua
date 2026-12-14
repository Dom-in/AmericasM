-- Buying at a shop: distance, prices from the server, licences, payment account, limits.
local function call(src, name, ...)
    Test.advanceTicks(1, 50)
    local ok, res = Test.awaitCallback(src, name, ...)
    Test.assert(ok, name .. " raised: " .. tostring(res))
    -- A reply too big for one engine event arrives as a marker; read the value it stands for.
    -- (big_replies.test.lua covers the client fetching the parts.)
    if type(res) == "table" and res.__asxParts ~= nil then
        Test.advanceTicks(2, 50)
        local owner, id = "asx-" .. name:match("^asx:([%w]+):"), res.__asxParts
        res = Test.callServerExport(owner, "AsxWirePeek", id)
    end
    return res
end
-- The harness refreshes the server's position cache when a player connects, not every tick, so a
-- move is followed by a throwaway connection.
local spare = 50
local function moveTo(x, y, z)
    Test.setLocalPlayerPos(x, y, z)
    spare = spare + 1
    Test.connectPlayer(spare, "Spare" .. spare, ("cta:00000000000000%02x"):format(spare))
    Test.advanceTicks(2, 50)
end
local function money(src, account)
    return Test.callServerExport("asx-core", "GetMoney", src, account)
end

Test.advanceTicks(30, 50)
Test.connectPlayer(1, "Sam", "cta:00000000000000b1")
local c = Test.callServerExport("asx-core", "CreateCharacter", 1, { firstname = "Sam", lastname = "Park", dob = "1988-08-08", sex = "m", height = 178, slot = 1 })
Test.assert(Test.callServerExport("asx-core", "LoadCharacter", 1, c.value).ok, "loaded")
local pockets = "player:" .. c.value

-- Far from the shop.
moveTo(0.0, 0.0, 0.0)
local r = call(1, "asx:shops:open", "downtown_market")
Test.assert(r.ok == false, "cannot open from far away")
r = call(1, "asx:shops:buy", "downtown_market", "water", 1, "cash")
Test.assert(r.ok == false and r.error == "you are too far away", "cannot buy from far away: " .. tostring(r.error))

-- At the shop.
moveTo(-5348.0, 3504.0, 66.8)
r = call(1, "asx:shops:open", "downtown_market")
Test.assert(r.ok == true, "opened: " .. tostring(r.error))
Test.assertEq(#r.items, 6, "market catalog")
Test.assertEq(r.cash, 500, "cash shown")

local cash = money(1, "cash")
r = call(1, "asx:shops:buy", "downtown_market", "water", 3, "cash")
Test.assert(r.ok == true, "bought water: " .. tostring(r.error))
Test.assertEq(r.total, 12, "server price")
Test.assertEq(money(1, "cash"), cash - 12, "cash charged")
Test.assertEq(Test.callServerExport("asx-inventory", "GetItemCount", pockets, "water"), 3, "water in pockets")

local bank = money(1, "bank")
r = call(1, "asx:shops:buy", "downtown_market", "bread", 2, "bank")
Test.assert(r.ok == true, "paid by card")
Test.assertEq(money(1, "bank"), bank - 6, "bank charged")
Test.assertEq(#Test.callServerExport("asx-core", "GetLedger", c.value, 10), 1, "card payment in the bank ledger")

-- Refusals.
r = call(1, "asx:shops:buy", "downtown_market", "lockpick", 1, "cash")
Test.assert(r.ok == false and r.error == "not sold here", "item not in this catalog")
r = call(1, "asx:shops:buy", "downtown_market", "water", 0, "cash")
Test.assert(r.ok == false, "zero refused")
r = call(1, "asx:shops:buy", "downtown_market", "water", 51, "cash")
Test.assert(r.ok == false, "over the per-purchase limit refused")
r = call(1, "asx:shops:buy", "downtown_market", "water", 1, "black_money")
Test.assert(r.ok == false, "dirty money refused")
r = call(1, "asx:shops:buy", "downtown_market", "phone", 2, "cash")
Test.assert(r.ok == false and r.error == "not enough cash", "not enough cash: " .. tostring(r.error))
Test.assertEq(Test.callServerExport("asx-inventory", "GetItemCount", pockets, "phone"), 0, "no phone without paying")

-- Licensed goods.
moveTo(-5294.6, 3496.5, 65.8)
r = call(1, "asx:shops:open", "westside_sporting")
Test.assert(r.ok and r.items[1].locked == true, "pistol locked without licence")
r = call(1, "asx:shops:buy", "westside_sporting", "weapon_pistol", 1, "bank")
Test.assert(r.ok == false and r.error == "you need a licence for that", "licence checked on the server")
Test.callServerExport("asx-core", "SetMetadata", 1, "licenses", { weapon = true })
r = call(1, "asx:shops:buy", "westside_sporting", "weapon_pistol", 1, "bank")
Test.assert(r.ok == true, "bought with licence: " .. tostring(r.error))
Test.assertEq(Test.callServerExport("asx-inventory", "GetItemCount", pockets, "weapon_pistol"), 1, "pistol in pockets")
