-- Buy, sell, storage and keys.
local function pause(seconds)
    local t = os.clock()
    while os.clock() - t < seconds do end
end
local function call(src, name, ...)
    pause(0.35)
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
local function core(name, ...)
    local r = Test.callServerExport("asx-core", name, ...)
    if type(r) == "table" and type(r.ok) == "boolean" then
        return r.ok, r.ok and r.value or r.error
    end
    return r
end
local function unit(r, id)
    for _, u in ipairs(r.units or {}) do
        if u.id == id then
            return u
        end
    end
end

Test.advanceTicks(40, 50)
-- Both players stand at the entrance: the local player is moved there before the second connects.
Test.setLocalPlayerPos(-5351.0, 3493.0, 66.8)
Test.connectPlayer(1, "Home", "cta:00000000000000c1")
local _, a = core("CreateCharacter", 1, { firstname = "Nia", lastname = "Park", dob = "1990-01-01", sex = "f", height = 165, slot = 1 })
core("LoadCharacter", 1, a)
Test.connectPlayer(2, "Guest", "cta:00000000000000c2")
local _, b = core("CreateCharacter", 2, { firstname = "Eli", lastname = "Ross", dob = "1990-01-01", sex = "m", height = 182, slot = 1 })
core("LoadCharacter", 2, b)
Test.advanceTicks(2, 50)

local r = call(1, "asx:housing:open", "harbor_plaza")
Test.assert(r.ok and #r.units == 4, "lobby open: " .. tostring(r.error))
Test.assert(unit(r, "hp_101").free, "unit free")
r = call(2, "asx:housing:open", "harbor_plaza")
Test.assert(not r.ok, "guest at the origin is too far")

r = call(1, "asx:housing:buy", "harbor_plaza", "hp_101", "bank")
Test.assert(not r.ok and r.error == "not enough money", "too expensive")
core("AddMoney", 1, "bank", 100000, "test")
r = call(1, "asx:housing:buy", "harbor_plaza", "hp_101", "bank")
Test.assert(r.ok and unit(r, "hp_101").mine, "bought: " .. tostring(r.error))
Test.assertEq(core("GetMoney", 1, "bank"), 60000, "paid 45,000")
r = call(1, "asx:housing:buy", "harbor_plaza", "hp_101", "bank")
Test.assert(not r.ok and r.error == "that home is already sold", "cannot buy twice")
Test.assertEq(core("GetMoney", 1, "bank"), 60000, "charged once")
r = call(1, "asx:housing:buy", "harbor_plaza", "hp_102", "bank")
Test.assert(r.ok, "second home")
r = call(1, "asx:housing:buy", "harbor_plaza", "hp_201", "bank")
Test.assert(not r.ok, "home limit")

r = call(1, "asx:housing:storage", "harbor_plaza", "hp_101")
Test.assert(r.ok, "storage opens: " .. tostring(r.error))
Test.assertEq(r.error, nil, "no error text when storage opens")
Test.assert(Test.callServerExport("asx-housing", "HasAccess", a, "hp_101"), "owner has access")
Test.assert(not Test.callServerExport("asx-housing", "HasAccess", b, "hp_101"), "guest has none")

r = call(1, "asx:housing:sell", "harbor_plaza", "hp_102")
Test.assert(r.ok and unit(r, "hp_102").free, "sold")
Test.assertEq(core("GetMoney", 1, "bank"), 15000 + 27000, "60% back")
r = call(1, "asx:housing:sell", "harbor_plaza", "hp_102")
Test.assert(not r.ok, "cannot sell twice")
Test.assertEq(#Test.callServerExport("asx-housing", "GetHomes", a), 1, "one home left")
