-- asx-housing edge cases: wrong arg types, unloaded player, disconnect while inside home,
-- rate limits, and home purchase/sale money + ownership conservation.
local spare = 85
local function moveTo(x, y, z)
    Test.setLocalPlayerPos(x, y, z)
    spare = spare + 1
    Test.connectPlayer(spare, "HomeSpare" .. spare, ("cta:0000000000000h%02x"):format(spare))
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
        res = Test.callServerExport("asx-housing", "AsxWirePeek", res.__asxParts)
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

Test.advanceTicks(5, 50)
if core("IsPlayerLoaded", 1) ~= true then
    Test.connectPlayer(1, "HomeOwner", "cta:0000000000000h01")
    local _, c1 = core("CreateCharacter", 1, { firstname = "Ho", lastname = "Owner", dob = "1990-01-01", sex = "f", height = 165, slot = 1 })
    core("LoadCharacter", 1, c1)
end
Test.connectPlayer(81, "HomeUnloaded", "cta:0000000000000h81")
Test.advanceTicks(1, 50)

local cid1 = core("GetPlayerData", 1).citizenid
moveTo(-5351.0, 3492.5, 66.8) -- harbor_plaza

-- 1. Unloaded player (81) refused everywhere.
Test.assert(call(81, "asx:housing:open", "harbor_plaza").ok == false, "unloaded open refused")
Test.assert(call(81, "asx:housing:buy", "harbor_plaza", "hp_201", "bank").ok == false, "unloaded buy refused")
Test.assert(call(81, "asx:housing:sell", "harbor_plaza", "hp_201").ok == false, "unloaded sell refused")
Test.assert(call(81, "asx:housing:storage", "harbor_plaza", "hp_201").ok == false, "unloaded storage refused")
Test.assert(call(81, "asx:housing:enter", "harbor_plaza", "hp_201").ok == false, "unloaded enter refused")
Test.assert(call(81, "asx:housing:outfits").ok == false, "unloaded outfits refused")

-- 2. Wrong argument types on exports & callbacks.
Test.assertEq(#Test.callServerExport("asx-housing", "GetHomes", nil), 0, "GetHomes nil")
Test.assertEq(#Test.callServerExport("asx-housing", "GetHomes", 123), 0, "GetHomes numeric")
Test.assertEq(Test.callServerExport("asx-housing", "HasAccess", nil, "hp_201"), false, "HasAccess nil cid")
Test.assertEq(Test.callServerExport("asx-housing", "HasAccess", cid1, nil), false, "HasAccess nil home")
Test.assertEq(Test.callServerExport("asx-housing", "HasAccess", cid1, "nosuch"), false, "HasAccess unknown home")
Test.assertEq(Test.callServerExport("asx-housing", "InsideHome", nil), nil, "InsideHome nil")
Test.assertEq(Test.callServerExport("asx-housing", "InsideHome", "abc"), nil, "InsideHome string")

pause(2.5)
for _, bad in ipairs({ 123, {}, "no_such_bldg" }) do
    pause(0.45)
    Test.assert(call(1, "asx:housing:open", bad).ok == false, "open rejects building=" .. tostring(bad))
end
pause(0.45)
Test.assert(call(1, "asx:housing:open", nil).ok == false, "open rejects nil building")
pause(0.45)
Test.assert(call(1, "asx:housing:buy", "harbor_plaza", nil, "bank").ok == false, "buy rejects nil unit")
pause(0.45)
Test.assert(call(1, "asx:housing:buy", "harbor_plaza", 123, "bank").ok == false, "buy rejects numeric unit")
pause(0.45)
Test.assert(call(1, "asx:housing:sell", "harbor_plaza", "no_unit").ok == false, "sell rejects unknown unit")

-- 3. Conservation: failed buy (unaffordable penthouse $150k) must leave bank & ownership unchanged.
local origBank = core("GetMoney", 1, "bank")
if origBank >= 150000 then
    core("SetMoney", 1, "bank", 5000, "cap")
end
Test.advanceTicks(1, 50)
local bankCap = core("GetMoney", 1, "bank")
pause(0.45)
Test.assert(call(1, "asx:housing:buy", "harbor_plaza", "hp_301", "bank").ok == false, "unaffordable penthouse refused")
Test.assertEq(core("GetMoney", 1, "bank"), bankCap, "bank unchanged on failed buy")
Test.assertEq(Test.callServerExport("asx-housing", "HasAccess", cid1, "hp_301"), false, "no ownership on failed buy")

-- Find a free unit (hp_201 or hp_301) and buy -> enter -> disconnect -> reload -> sell -> verify conservation!
local openState = call(1, "asx:housing:open", "harbor_plaza")
Test.assert(openState.ok == true, "opened harbor_plaza")
local freeUnit
for _, u in ipairs(openState.units) do
    if u.free then
        freeUnit = u
        break
    end
end
Test.assert(freeUnit ~= nil, "at least one free unit for edge test")

core("SetMoney", 1, "bank", freeUnit.price + 1000, "home fund")
Test.advanceTicks(1, 50)
pause(0.45)
local bought = call(1, "asx:housing:buy", "harbor_plaza", freeUnit.id, "bank")
Test.assert(bought.ok == true, "bought " .. freeUnit.id .. ": " .. tostring(bought.error))
Test.assertEq(core("GetMoney", 1, "bank"), 1000, "exact purchase price deducted")

-- Enter home, test bad wardrobe inputs, then disconnect while inside!
pause(0.45)
Test.assert(call(1, "asx:housing:enter", "harbor_plaza", freeUnit.id).ok == true, "entered home")
Test.assertEq(Test.callServerExport("asx-housing", "InsideHome", 1), freeUnit.id, "tracked inside home")
pause(0.45)
Test.assert(call(1, "asx:housing:outfit:save", nil).ok == false, "outfit save rejects nil name")
pause(0.45)
Test.assert(call(1, "asx:housing:outfit:save", "!!!").ok == false, "outfit save rejects symbol-only name")
pause(0.45)
Test.assert(call(1, "asx:housing:outfit:wear", "NoSuchOutfit").ok == false, "outfit wear rejects unknown")
pause(0.45)
Test.assert(call(1, "asx:housing:outfit:delete", nil).ok == false, "outfit delete rejects nil")

-- Disconnect while inside home: InsideHome cleared cleanly!
Test.callServerExport("asx-core", "AsxEngineEmit", "playerDropped", 1, "disconnected")
Test.advanceTicks(2, 50)
Test.assertEq(Test.callServerExport("asx-housing", "InsideHome", 1), nil, "inside state cleared on disconnect")
pause(0.45)
Test.assert(call(1, "asx:housing:outfits").ok == false, "wardrobe refused after drop")
Test.assert(core("LoadCharacter", 1, cid1) == true, "reloaded owner")
Test.advanceTicks(1, 50)

-- Sell home: exact sellBack refund, and second sell refused with zero extra money!
local bankBeforeSell = core("GetMoney", 1, "bank")
pause(0.45)
local sold = call(1, "asx:housing:sell", "harbor_plaza", freeUnit.id)
Test.assert(sold.ok == true, "sold home: " .. tostring(sold.error))
Test.assertEq(core("GetMoney", 1, "bank"), bankBeforeSell + freeUnit.sellFor, "exact sell-back refunded")
pause(0.45)
Test.assert(call(1, "asx:housing:sell", "harbor_plaza", freeUnit.id).ok == false, "cannot sell home twice")
Test.assertEq(core("GetMoney", 1, "bank"), bankBeforeSell + freeUnit.sellFor, "no double refund")

-- 4. Rate limit on asx:housing (8 per 3s) and recovery.
pause(2.5)
local hitThrottle = false
for _ = 1, 14 do
    local rt = call(1, "asx:housing:open", "harbor_plaza")
    if not rt.ok and rt.error == "slow down" then
        hitThrottle = true
        break
    end
end
Test.assert(hitThrottle == true, "housing throttle triggered")
pause(1.0)
Test.assert(call(1, "asx:housing:open", "harbor_plaza").ok == true, "housing recovers after throttle drain")
