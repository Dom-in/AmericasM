-- asx-shops edge cases: wrong arg types, unloaded player, disconnect mid-action,
-- rate limits, and personal + company money/item conservation.
local spare = 85
local function moveTo(x, y, z)
    Test.setLocalPlayerPos(x, y, z)
    spare = spare + 1
    Test.connectPlayer(spare, "ShopSpare" .. spare, ("cta:0000000000000s%02x"):format(spare))
    Test.advanceTicks(2, 50)
end
local function pause(seconds)
    local t = os.clock()
    while os.clock() - t < seconds do end
end
local function call(src, name, ...)
    Test.advanceTicks(1, 50)
    local ok, res = Test.awaitCallback(src, name, ...)
    Test.assert(ok, name .. " raised: " .. tostring(res))
    if type(res) == "table" and res.__asxParts ~= nil then
        Test.advanceTicks(2, 50)
        res = Test.callServerExport("asx-shops", "AsxWirePeek", res.__asxParts)
    end
    return res
end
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
if core("IsPlayerLoaded", 1) ~= true then
    Test.connectPlayer(1, "Shopper", "cta:0000000000000s01")
    local okC, cid = core("CreateCharacter", 1, { firstname = "Sam", lastname = "Shop", dob = "1990-01-01", sex = "m", height = 180, slot = 1 })
    Test.assert(okC == true, "created shopper: " .. tostring(cid))
    Test.assert(core("LoadCharacter", 1, cid) == true, "loaded shopper")
end
Test.connectPlayer(81, "ShopUnloaded", "cta:0000000000000s81")
Test.advanceTicks(1, 50)

local cid1 = core("GetPlayerData", 1).citizenid
local p1 = inv("PlayerInventoryId", 1)

-- 1. Unloaded player cannot open or buy.
Test.assert(call(81, "asx:shops:open", "downtown_market").ok == false, "unloaded open refused")
Test.assert(call(81, "asx:shops:buy", "downtown_market", "bread", 1, "cash").ok == false, "unloaded buy refused")

-- 2. Wrong argument types at a valid shop.
moveTo(-5348.0, 3505.0, 66.8) -- downtown_market
Test.assert(call(1, "asx:shops:open", nil).ok == false, "open nil shop")
Test.assert(call(1, "asx:shops:open", 123).ok == false, "open numeric shop")
Test.assert(call(1, "asx:shops:open", "no_such_shop").ok == false, "open unknown shop")

local cash0 = core("GetMoney", 1, "cash")
local bank0 = core("GetMoney", 1, "bank")
local bread0 = inv("GetItemCount", p1, "bread")

pause(2.5)
local badCounts = table.pack(nil, "abc", "", 1.5, "1.5", 0, -3, 0 / 0, 1 / 0, 51, 9999)
for i = 1, badCounts.n do
    local badCount = badCounts[i]
    pause(0.35)
    local r = call(1, "asx:shops:buy", "downtown_market", "bread", badCount, "cash")
    Test.assert(not r.ok, "buy rejects count=" .. tostring(badCount))
end
local badAccts = table.pack(nil, 123, "black_money", "gold", {})
for i = 1, badAccts.n do
    local badAcct = badAccts[i]
    pause(0.35)
    local r = call(1, "asx:shops:buy", "downtown_market", "bread", 1, badAcct)
    Test.assert(not r.ok, "buy rejects account=" .. tostring(badAcct))
end
pause(0.35)
Test.assert(not call(1, "asx:shops:buy", "downtown_market", nil, 1, "cash").ok, "buy rejects nil item")
pause(0.35)
Test.assert(not call(1, "asx:shops:buy", "downtown_market", 123, 1, "cash").ok, "buy rejects numeric item")
pause(0.35)
Test.assert(not call(1, "asx:shops:buy", "downtown_market", "weapon_pistol", 1, "cash").ok, "buy rejects item not in catalog")

-- Conservation: no money or items changed after invalid purchases.
Test.assertEq(core("GetMoney", 1, "cash"), cash0, "cash conserved")
Test.assertEq(core("GetMoney", 1, "bank"), bank0, "bank conserved")
Test.assertEq(inv("GetItemCount", p1, "bread"), bread0, "bread conserved")

-- 3. Police armory overweight refund conservation: company money must be refunded if pockets full.
moveTo(-5290.0, 3510.0, 67.0) -- police_armory
core("SetJob", 1, "police", 2)
core("SetDuty", 1, true)
core("AddSocietyMoney", "police", 50000, "armory test")
Test.advanceTicks(1, 50)
local soc0 = core("GetSocietyMoney", "police")
local pistols0 = inv("GetItemCount", p1, "weapon_pistol")
pause(0.5)
-- 45 pistols (1800g each = 81kg > 30kg max weight) must fail and refund society account completely.
local rHeavy = call(1, "asx:shops:buy", "police_armory", "weapon_pistol", 45, "bank")
Test.assert(not rHeavy.ok, "armory overweight refused: " .. tostring(rHeavy.error))
Test.assertEq(core("GetSocietyMoney", "police"), soc0, "police society money refunded on armory overweight")
Test.assertEq(inv("GetItemCount", p1, "weapon_pistol"), pistols0, "no pistols created on armory overweight")

-- 4. Disconnect mid-shopping: purchase refused after disconnect, balances/items preserved on reload.
moveTo(-5348.0, 3505.0, 66.8)
pause(0.5)
local rb = call(1, "asx:shops:buy", "downtown_market", "bread", 2, "cash")
Test.assert(rb.ok == true, "bought 2 bread before drop: " .. tostring(rb.error))
local cashAfterBuy = core("GetMoney", 1, "cash")
local breadAfterBuy = inv("GetItemCount", p1, "bread")
Test.callServerExport("asx-core", "AsxEngineEmit", "playerDropped", 1, "disconnected")
Test.advanceTicks(2, 50)
Test.assert(not call(1, "asx:shops:buy", "downtown_market", "bread", 1, "cash").ok, "buy refused after drop")
Test.assert(core("LoadCharacter", 1, cid1) == true, "reloaded shopper")
Test.advanceTicks(2, 50)
Test.assertEq(core("GetMoney", 1, "cash"), cashAfterBuy, "cash conserved across drop")
Test.assertEq(inv("GetItemCount", p1, "bread"), breadAfterBuy, "bread conserved across drop")

-- 5. Rate limit on asx:shops:buy (10 per 4s) and recovery.
pause(2.5)
local hitThrottle = false
for _ = 1, 15 do
    local rt = call(1, "asx:shops:buy", "downtown_market", "no_such", 1, "cash")
    if not rt.ok and rt.error == "slow down" then
        hitThrottle = true
        break
    end
end
Test.assert(hitThrottle == true, "shops buy throttle triggered")
pause(1.0)
local rAfter = call(1, "asx:shops:buy", "downtown_market", "bread", 1, "cash")
Test.assert(rAfter.ok == true, "shops buy recovers after throttle drain: " .. tostring(rAfter.error))
