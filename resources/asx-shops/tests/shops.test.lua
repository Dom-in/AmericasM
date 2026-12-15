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
local allItems = Test.callServerExport("asx-inventory", "GetItems")
for _, it in ipairs(r.items) do
    Test.assert(allItems[it.item] ~= nil, "shop item exists in ASXItems: " .. tostring(it.item))
    Test.assertEq(it.icon, allItems[it.item].icon, "shop item icon matches items.lua for " .. tostring(it.item))
end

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

-- Pharmacy at Harbor Medical: an ordinary shop. (The rate limit counts CPU seconds.)
local t0 = os.clock()
while os.clock() - t0 < 3 do end
moveTo(-5340.0, 3495.0, 66.8)
r = call(1, "asx:shops:buy", "harbor_pharmacy", "medkit", 1, "bank")
Test.assert(r.ok == true, "medkit bought: " .. tostring(r.error))

-- Police armory: on-duty police only, and the company account pays.
moveTo(-5290.0, 3510.0, 67.0)
r = call(1, "asx:shops:open", "police_armory")
Test.assert(r.ok == false and r.error == "for staff on duty only", "civilians kept out: " .. tostring(r.error))
r = call(1, "asx:shops:buy", "police_armory", "radio", 1, "company")
Test.assert(r.ok == false and r.error == "for staff on duty only", "civilians cannot buy")
Test.callServerExport("asx-core", "SetJob", 1, "police", 0)
Test.callServerExport("asx-core", "SetDuty", 1, true)
Test.advanceTicks(2, 50)
r = call(1, "asx:shops:open", "police_armory")
Test.assert(r.ok and r.company ~= nil, "armory opens on duty, charged to the company: " .. tostring(r.error))
-- An empty company account buys nothing.
local radios = Test.callServerExport("asx-inventory", "GetItemCount", pockets, "radio")
r = call(1, "asx:shops:buy", "police_armory", "radio", 1, "company")
Test.assert(r.ok == false and r.error == "the company cannot afford that", "empty company account: " .. tostring(r.error))
Test.assert(Test.callServerExport("asx-core", "AddSocietyMoney", "police", 1000, "budget").ok, "police budget")
cash, bank = money(1, "cash"), money(1, "bank")
r = call(1, "asx:shops:buy", "police_armory", "radio", 2, "company")
Test.assert(r.ok == true and r.company == true, "radios issued: " .. tostring(r.error))
Test.assertEq(Test.callServerExport("asx-inventory", "GetItemCount", pockets, "radio"), radios + 2, "two radios")
Test.assertEq(Test.callServerExport("asx-core", "GetSocietyMoney", "police"), 800, "company charged 200")
Test.assertEq(money(1, "cash"), cash, "officer's cash untouched")
Test.assertEq(money(1, "bank"), bank, "officer's bank untouched")
-- Too much to carry: the company gets its money back.
Test.assert(Test.callServerExport("asx-core", "AddSocietyMoney", "police", 50000, "budget").ok, "bigger budget")
r = call(1, "asx:shops:buy", "police_armory", "weapon_pistol", 45, "company")
Test.assert(r.ok == false and r.error == "you cannot carry that much", "45 pistols do not fit: " .. tostring(r.error))
Test.assertEq(Test.callServerExport("asx-core", "GetSocietyMoney", "police"), 50800, "refunded")
Test.callServerExport("asx-core", "SetDuty", 1, false)
Test.advanceTicks(2, 50)
r = call(1, "asx:shops:buy", "police_armory", "radio", 1, "company")
Test.assert(r.ok == false and r.error == "for staff on duty only", "off duty: no armory")
