-- asx-billing edge cases: wrong arg types, unloaded player, disconnect mid-action,
-- rate limits, and money + bill conservation invariants.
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
        res = Test.callServerExport("asx-billing", "AsxWirePeek", res.__asxParts)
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
Test.connectPlayer(80, "BillSender", "cta:0000000000000i80")
Test.connectPlayer(81, "BillUnloaded", "cta:0000000000000i81")
Test.connectPlayer(82, "BillPayer", "cta:0000000000000i82")
Test.advanceTicks(1, 50)

local okA, cidA = core("CreateCharacter", 80, { firstname = "Bi", lastname = "Send", dob = "1990-01-01", sex = "m", height = 180, slot = 1 })
local okB, cidB = core("CreateCharacter", 82, { firstname = "Bi", lastname = "Pay", dob = "1991-01-01", sex = "f", height = 165, slot = 1 })
Test.assert(okA and core("LoadCharacter", 80, cidA) == true, "sender loaded")
Test.assert(okB and core("LoadCharacter", 82, cidB) == true, "payer loaded")
Test.advanceTicks(1, 50)

local function totalMoney()
    return core("GetMoney", 80, "cash") + core("GetMoney", 80, "bank")
        + core("GetMoney", 82, "cash") + core("GetMoney", 82, "bank")
        + (core("GetSocietyMoney", "police") or 0)
end
local sum0 = totalMoney()

-- 1. Unloaded player (81) refused on every callback and export.
Test.assert(call(81, "asx:billing:list").ok == false, "unloaded list refused")
Test.assert(call(81, "asx:billing:send", 82, 50, "Test", false).ok == false, "unloaded send refused")
Test.assert(call(81, "asx:billing:pay", 1, "bank").ok == false, "unloaded pay refused")
Test.assert(call(81, "asx:billing:decline", 1).ok == false, "unloaded decline refused")
Test.assert(call(81, "asx:billing:cancel", 1).ok == false, "unloaded cancel refused")
Test.assert(Test.callServerExport("asx-billing", "SendBill", 81, 82, 50, "Test", false).ok == false, "SendBill unloaded sender refused")
Test.assert(Test.callServerExport("asx-billing", "SendBill", 80, 81, 50, "Test", false).ok == false, "SendBill unloaded target refused")

-- 2. Wrong argument types on SendBill, GetBills, pay/decline/cancel.
Test.assertEq(Test.callServerExport("asx-billing", "GetBills", nil), nil, "GetBills nil")
Test.assertEq(Test.callServerExport("asx-billing", "GetBills", 123), nil, "GetBills numeric")
local badAmts = table.pack(nil, "abc", "", 1.5, "1.5", 0, -50, 0 / 0, 1 / 0, 5000000, {})
for i = 1, badAmts.n do
    local v = badAmts[i]
    Test.assert(Test.callServerExport("asx-billing", "SendBill", 80, 82, v, "Valid reason", false).ok == false, "SendBill rejects amount=" .. tostring(v))
end
local badLabels = table.pack(nil, 123, {}, "", "x", "   ")
for i = 1, badLabels.n do
    Test.assert(Test.callServerExport("asx-billing", "SendBill", 80, 82, 50, badLabels[i], false).ok == false, "SendBill rejects label=" .. tostring(badLabels[i]))
end
Test.assert(Test.callServerExport("asx-billing", "SendBill", 80, 80, 50, "Self bill", false).ok == false, "cannot bill self")
Test.assert(Test.callServerExport("asx-billing", "SendBill", nil, 82, 50, "Nil src", false).ok == false, "nil src refused")
Test.assert(Test.callServerExport("asx-billing", "SendBill", 80, nil, 50, "Nil dst", false).ok == false, "nil target refused")

local badIds = table.pack(nil, "abc", 1.5, -1, 0, 999999, {})
for i = 1, badIds.n do
    pause(0.4)
    Test.assert(call(82, "asx:billing:pay", badIds[i], "bank").ok == false, "pay rejects id=" .. tostring(badIds[i]))
    pause(0.4)
    Test.assert(call(82, "asx:billing:decline", badIds[i]).ok == false, "decline rejects id=" .. tostring(badIds[i]))
    pause(0.4)
    Test.assert(call(80, "asx:billing:cancel", badIds[i]).ok == false, "cancel rejects id=" .. tostring(badIds[i]))
end
Test.assertEq(totalMoney(), sum0, "money conserved after invalid billing calls")

-- 3. Disconnect mid-billing + double-pay refusal + conservation.
local sent = Test.callServerExport("asx-billing", "SendBill", 80, 82, 250, "Repair service", false)
Test.assert(sent.ok == true and type(sent.value) == "number", "bill created: " .. tostring(sent.error))
local billId = sent.value
local bigBill = Test.callServerExport("asx-billing", "SendBill", 80, 82, 99999, "Too big", false)
Test.assert(bigBill.ok == true, "big bill created")

-- Payer disconnects before paying.
Test.callServerExport("asx-core", "AsxEngineEmit", "playerDropped", 82, "disconnected")
Test.advanceTicks(2, 50)
pause(0.4)
Test.assert(call(82, "asx:billing:pay", billId, "bank").ok == false, "cannot pay while disconnected")
Test.assert(core("LoadCharacter", 82, cidB) == true, "payer reconnected")
Test.advanceTicks(2, 50)

-- Paying unaffordable bill fails and leaves balances unchanged.
pause(0.4)
Test.assert(call(82, "asx:billing:pay", bigBill.value, "bank").ok == false, "cannot pay unaffordable bill")
Test.assertEq(totalMoney(), sum0, "sum conserved after failed pay")

-- Sender cannot pay their own sent bill; payer pays once and cannot pay twice.
pause(0.4)
Test.assert(call(80, "asx:billing:pay", billId, "bank").ok == false, "sender cannot pay recipient's bill")
pause(0.4)
local paid = call(82, "asx:billing:pay", billId, "bank")
Test.assert(paid.ok == true, "bill paid: " .. tostring(paid.error))
Test.assertEq(totalMoney(), sum0, "sum conserved after bill payment")
pause(0.4)
Test.assert(call(82, "asx:billing:pay", billId, "bank").ok == false, "bill cannot be paid twice")
Test.assertEq(totalMoney(), sum0, "sum conserved after duplicate pay attempt")

-- 4. Rate limit on asx:billing:send (6 per 1s) and recovery.
pause(1.2)
local hitThrottle = false
for _ = 1, 10 do
    local rs = call(80, "asx:billing:send", 82, -1, "Bad", false)
    if not rs.ok and rs.error == "slow down" then
        hitThrottle = true
        break
    end
end
Test.assert(hitThrottle == true, "billing send throttle triggered")
pause(1.2)
local okAfter = call(80, "asx:billing:send", 82, 10, "After drain", false)
Test.assert(okAfter.ok == true, "billing send recovers after throttle drain: " .. tostring(okAfter.error))
