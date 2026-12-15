-- Bills: send rules, pay once only, company bills into the company account, decline and cancel.
local function pause(seconds)
    local t = os.clock()
    while os.clock() - t < seconds do end
end
local function call(src, name, ...)
    pause(0.3)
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
-- The harness puts new players at the origin and moves only the first one (the local player).
Test.connectPlayer(1, "Cop", "cta:00000000000000e1")
Test.connectPlayer(2, "Driver", "cta:00000000000000e2")
local _, cop = core("CreateCharacter", 1, { firstname = "Dana", lastname = "Reyes", dob = "1988-03-02", sex = "f", height = 170, slot = 1 })
local _, drv = core("CreateCharacter", 2, { firstname = "Tom", lastname = "Kane", dob = "1991-07-11", sex = "m", height = 182, slot = 1 })
core("LoadCharacter", 1, cop)
core("LoadCharacter", 2, drv)
Test.advanceTicks(2, 50)

-- Personal bill.
local r = call(1, "asx:billing:send", 2, 250, "Car repair")
Test.assert(r.ok, "personal bill sent: " .. tostring(r.error))
r = call(1, "asx:billing:send", 1, 10, "Self")
Test.assert(not r.ok, "cannot bill yourself")
r = call(1, "asx:billing:send", 2, 0, "Zero")
Test.assert(not r.ok, "zero refused")
r = call(1, "asx:billing:send", 2, 5000000, "Huge")
Test.assert(not r.ok, "over the limit refused")
r = call(1, "asx:billing:send", 2, 10, " ")
Test.assert(not r.ok and r.error == "add a reason", "reason needed")
r = call(1, "asx:billing:send", 2, 100, "Fine", true)
Test.assert(not r.ok and r.error == "your job cannot send bills", "civilian cannot send company bills")

r = call(2, "asx:billing:list")
Test.assert(r.ok and #r.bills.toPay == 1, "driver sees one bill")
local bill = r.bills.toPay[1]
Test.assertEq(bill.from, "Dana Reyes", "from name")
Test.assertEq(bill.amount, 250, "amount")

r = call(1, "asx:billing:pay", bill.id, "bank")
Test.assert(not r.ok, "sender cannot pay a bill they sent")
r = call(2, "asx:billing:pay", bill.id, "bank")
Test.assert(r.ok, "paid: " .. tostring(r.error))
Test.assertEq(core("GetMoney", 2, "bank"), 4750, "driver charged")
Test.assertEq(core("GetMoney", 1, "bank"), 5250, "sender got it")
r = call(2, "asx:billing:pay", bill.id, "bank")
Test.assert(not r.ok and r.error == "this bill is already paid", "second payment refused")
Test.assertEq(core("GetMoney", 2, "bank"), 4750, "charged only once")

-- Company bill.
core("SetJob", 1, "police", 1)
core("SetDuty", 1, false)
r = call(1, "asx:billing:send", 2, 400, "Speeding", true)
Test.assert(not r.ok and r.error == "go on duty first", "off duty refused")
core("SetDuty", 1, true)
r = call(1, "asx:billing:send", 2, 400, "Speeding", true)
Test.assert(r.ok, "company bill sent: " .. tostring(r.error))
r = call(2, "asx:billing:list")
local fine = r.bills.toPay[1]
Test.assertEq(fine.from, "Police", "from the company")
Test.assert(fine.company, "marked as company bill")
r = call(2, "asx:billing:pay", fine.id, "cash")
Test.assert(r.ok, "fine paid in cash: " .. tostring(r.error))
Test.assertEq(core("GetMoney", 2, "cash"), 100, "cash charged")
Test.assertEq(core("GetSocietyMoney", "police"), 400, "company got it")
Test.assertEq(core("GetMoney", 1, "bank"), 5250, "officer not paid personally")

-- Not enough money.
r = call(1, "asx:billing:send", 2, 900000, "Big fine", true)
local big = r.ok and call(2, "asx:billing:list").bills.toPay[1]
r = call(2, "asx:billing:pay", big.id, "bank")
Test.assert(not r.ok and r.error == "not enough money", "cannot pay without money")
r = call(1, "asx:billing:decline", big.id)
Test.assert(not r.ok, "sender cannot decline")
r = call(2, "asx:billing:decline", big.id)
Test.assert(r.ok, "recipient declines")
r = call(2, "asx:billing:pay", big.id, "bank")
Test.assert(not r.ok, "declined bill cannot be paid")

-- Cancel by sender.
r = call(1, "asx:billing:send", 2, 20, "Coffee")
local coffee = call(2, "asx:billing:list").bills.toPay[1]
r = call(2, "asx:billing:cancel", coffee.id)
Test.assert(not r.ok, "recipient cannot cancel")
r = call(1, "asx:billing:cancel", coffee.id)
Test.assert(r.ok and #r.bills.sent >= 1, "sender cancels and sees sent list")

-- Distance: move the officer away (positions refresh when someone connects).
Test.setLocalPlayerPos(100, 0, 0)
Test.connectPlayer(3, "Spare", "cta:00000000000000e3")
Test.advanceTicks(2, 50)
r = call(1, "asx:billing:send", 2, 10, "Far away")
Test.assert(not r.ok and r.error == "you need to be next to them", "too far refused")
