-- Boss menu rules and payday.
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
local function character(src, first)
    Test.connectPlayer(src, first, ("cta:00000000000000f%d"):format(src))
    local _, cid = core("CreateCharacter", src, { firstname = first, lastname = "Test", dob = "1990-01-01", sex = "x", height = 175, slot = 1 })
    core("LoadCharacter", src, cid)
    return cid
end

Test.advanceTicks(40, 50)
local chief = character(1, "Chief")
local new = character(2, "Rookie")
local other = character(3, "Other")
Test.advanceTicks(2, 50)

local r = call(1, "asx:society:open")
Test.assert(not r.ok, "civilian cannot open the boss menu")

core("SetJob", 1, "police", 4)
r = call(1, "asx:society:open")
Test.assert(r.ok, "boss opens menu: " .. tostring(r.error))
Test.assertEq(r.company.name, "police", "company")
Test.assertEq(#r.staff, 1, "one employee (the boss)")
Test.assertEq(#r.ranks, 5, "five ranks")

r = call(1, "asx:society:hire", 2, 4)
Test.assert(not r.ok, "cannot hire at own rank")
r = call(1, "asx:society:hire", 2, 0)
Test.assert(r.ok, "hired: " .. tostring(r.error))
Test.assertEq(#r.staff, 2, "two employees")
r = call(1, "asx:society:hire", 2, 0)
Test.assert(not r.ok, "cannot hire twice")

r = call(1, "asx:society:rank", new, 2)
Test.assert(r.ok, "promoted: " .. tostring(r.error))
r = call(1, "asx:society:rank", chief, 1)
Test.assert(not r.ok, "cannot change own rank")
r = call(1, "asx:society:rank", other, 1)
Test.assert(not r.ok, "cannot rank someone from outside")

r = call(1, "asx:society:wage", 2, 20000)
Test.assert(not r.ok, "wage over the cap refused")
r = call(1, "asx:society:wage", 2, 300)
Test.assert(r.ok, "wage set")
Test.assertEq(Test.callServerExport("asx-society", "GetWage", "police", 2), 300, "wage stored")

r = call(1, "asx:society:storage")
Test.assert(r.ok, "company storage opens: " .. tostring(r.error))

-- Payday: company pays on-duty staff; a company with no money pays nothing.
core("SetDuty", 2, true)
local bank = core("GetMoney", 2, "bank")
Test.assert(Test.callServerExport("asx-society", "RunPayday") == true, "payday started")
Test.advanceTicks(6, 50)
Test.assertEq(core("GetMoney", 2, "bank"), bank, "no wage from an empty company")
core("AddSocietyMoney", "police", 1000, "test funding")
Test.callServerExport("asx-society", "RunPayday")
Test.advanceTicks(6, 50)
Test.assertEq(core("GetMoney", 2, "bank"), bank + 300, "wage paid")
Test.assertEq(core("GetSocietyMoney", "police"), 700, "company paid it")
local otherBank = core("GetMoney", 3, "bank")
Test.callServerExport("asx-society", "RunPayday")
Test.advanceTicks(6, 50)
Test.assertEq(core("GetMoney", 3, "bank"), otherBank + 50, "unemployed get the benefit")

-- Fire, including an offline employee.
core("UnloadCharacter", 2)
r = call(1, "asx:society:fire", new)
Test.assert(r.ok, "fired while offline: " .. tostring(r.error))
Test.assertEq(#r.staff, 1, "back to one")
