-- Bank and ATM: place and distance checks, deposits only at a branch, transfers by account number
-- or player id, paged history, company account for bosses only.
local spare = 60
local function moveTo(x, y, z)
    Test.setLocalPlayerPos(x, y, z)
    spare = spare + 1
    Test.connectPlayer(spare, "Spare" .. spare, ("cta:00000000000000%02x"):format(spare))
    Test.advanceTicks(2, 50)
end
-- Request throttles refill with CPU time (os.clock), which a fast test barely uses; spend a
-- little between requests as a person would between clicks.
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

Test.advanceTicks(30, 50)
Test.connectPlayer(1, "Ann", "cta:00000000000000d1")
Test.connectPlayer(2, "Ben", "cta:00000000000000d2")
local _, ann = core("CreateCharacter", 1, { firstname = "Ann", lastname = "Holt", dob = "1990-01-01", sex = "f", height = 165, slot = 1 })
local _, ben = core("CreateCharacter", 2, { firstname = "Ben", lastname = "Ortiz", dob = "1990-01-01", sex = "m", height = 180, slot = 1 })
core("LoadCharacter", 1, ann)
core("LoadCharacter", 2, ben)

moveTo(0, 0, 0)
local r = call(1, "asx:banking:open", "harbor_central")
Test.assert(r.ok == false, "too far from the bank")

moveTo(-5352.0, 3476.5, 66.8)
r = call(1, "asx:banking:open", "harbor_central")
Test.assert(r.ok == true, "bank opened: " .. tostring(r.error))
Test.assertEq(r.bank, 5000, "starting bank")
Test.assertEq(r.company, nil, "no company for a civilian")

r = call(1, "asx:banking:deposit", "harbor_central", 200)
Test.assert(r.ok == true and r.cash == 300 and r.bank == 5200, "deposit")
r = call(1, "asx:banking:deposit", "harbor_central", 1000)
Test.assert(r.ok == false and r.error == "not enough money", "cannot deposit more than carried")
r = call(1, "asx:banking:withdraw", "harbor_central", 100)
Test.assert(r.ok == true and r.cash == 400, "withdraw")
r = call(1, "asx:banking:withdraw", "harbor_central", -5)
Test.assert(r.ok == false, "negative refused")
r = call(1, "asx:banking:withdraw", "harbor_central", 1.5)
Test.assert(r.ok == false, "fraction refused")
r = call(1, "asx:banking:deposit", "alpha_station_atm", 10)
Test.assert(r.ok == false, "ATM far away / no deposits")

-- Citizen ids may start with a digit; they are still read as account numbers, not server ids.
r = call(1, "asx:banking:transfer", "harbor_central", "2ZZZZZZZ", 1, "Nobody")
Test.assert(r.ok == false and r.error ~= "no account with that number", "digit-first account number is looked up: " .. tostring(r.error))
r = call(1, "asx:banking:transfer", "harbor_central", ben, 300, "Rent")
Test.assert(r.ok == true and r.bank == 4800, "transfer by account number: " .. tostring(r.error))
Test.assertEq(core("GetMoney", 2, "bank"), 5300, "recipient got it")
r = call(1, "asx:banking:transfer", "harbor_central", 2, 50)
Test.assert(r.ok == true, "transfer by player id")
r = call(1, "asx:banking:transfer", "harbor_central", "NOBODY12", 50)
Test.assert(r.ok == false, "unknown account refused")
r = call(1, "asx:banking:transfer", "harbor_central", ann, 50)
Test.assert(r.ok == false, "cannot send to yourself")
Test.assertEq(r.ok, false, "self")

r = call(1, "asx:banking:history", "harbor_central", "personal")
Test.assert(r.ok and #r.history == 4, "history has 4 rows: " .. tostring(r.history and #r.history))
r = call(1, "asx:banking:history", "harbor_central", "company")
Test.assert(r.ok == false, "no company history for a civilian")

-- Company account for the boss.
r = call(1, "asx:banking:company", "harbor_central", "deposit", 100)
Test.assert(r.ok == false and r.error == "only the boss can do that", "not a boss")
core("SetJob", 1, "police", 4)
r = call(1, "asx:banking:open", "harbor_central")
Test.assert(r.company and r.company.name == "police", "boss sees the company")
r = call(1, "asx:banking:company", "harbor_central", "deposit", 1000)
Test.assert(r.ok == true and r.company.balance == 1000, "boss deposit: " .. tostring(r.error))
r = call(1, "asx:banking:company", "harbor_central", "withdraw", 5000)
Test.assert(r.ok == false, "company overdraft refused")
r = call(1, "asx:banking:company", "harbor_central", "withdraw", 400)
Test.assert(r.ok == true and r.company.balance == 600, "boss withdraw")
r = call(1, "asx:banking:history", "harbor_central", "company")
Test.assert(r.ok and #r.history == 2, "company history")
