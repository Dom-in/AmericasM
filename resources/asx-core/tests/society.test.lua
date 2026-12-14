-- Company accounts: deposits, withdrawals, overdraft refusal, ledgers on both sides.
local function call(name, ...)
    local r = Test.callServerExport("asx-core", name, ...)
    if type(r) == "table" and type(r.ok) == "boolean" then
        return r.ok, r.ok and r.value or r.error
    end
    return r
end
Test.advanceTicks(30, 50)
Test.connectPlayer(9, "Boss", "cta:00000000000000c1")
local okC, cid = call("CreateCharacter", 9, { firstname = "Rita", lastname = "Vance", dob = "1980-04-04", sex = "f", height = 168, slot = 1 })
Test.assert(okC and call("LoadCharacter", 9, cid) == true, "boss loaded: " .. tostring(cid))

Test.assertEq(call("GetSocietyMoney", "police"), 0, "police account exists")
Test.assertEq(call("GetSocietyMoney", "unemployed"), nil, "no account for unemployed")

local ok, bal = call("SocietyDeposit", 9, "police", "bank", 1000, "donation")
Test.assert(ok and bal == 1000, "deposit: " .. tostring(bal))
Test.assertEq(call("GetMoney", 9, "bank"), 4000, "player bank charged")
Test.assertEq(#call("GetLedger", "police", 10), 1, "company ledger")
Test.assertEq(#call("GetLedger", cid, 10), 1, "personal ledger")

ok = call("SocietyWithdraw", 9, "police", "cash", 1500, "too much")
Test.assert(ok == false, "company overdraft refused")
Test.assertEq(call("GetMoney", 9, "cash"), 500, "cash untouched")
ok, bal = call("SocietyWithdraw", 9, "police", "cash", 400, "payout")
Test.assert(ok and bal == 600, "withdraw")
Test.assertEq(call("GetMoney", 9, "cash"), 900, "cash paid")

Test.assert(call("SocietyDeposit", 9, "police", "cash", 5000, "x") == false, "player overdraft refused")
Test.assert(call("SocietyDeposit", 9, "nosuch", "cash", 1, "x") == false, "unknown company refused")
Test.assert(call("SocietyDeposit", 9, "police", "black_money", 1, "x") == false, "dirty money refused")
ok, bal = call("AddSocietyMoney", "police", 250, "grant")
Test.assert(ok and bal == 850, "add company money")
Test.assert(call("RemoveSocietyMoney", "police", 10000, "x") == false, "remove more than held refused")
Test.assertEq(call("GetSocietyMoney", "police"), 850, "balance kept")

-- Deposit and withdraw between a player's own accounts.
local cash, bank = call("GetMoney", 9, "cash"), call("GetMoney", 9, "bank")
Test.assert(call("MoveMoney", 9, "cash", "bank", 100, "deposit") == true, "deposit cash")
Test.assertEq(call("GetMoney", 9, "cash"), cash - 100, "cash down")
Test.assertEq(call("GetMoney", 9, "bank"), bank + 100, "bank up")
Test.assert(call("MoveMoney", 9, "cash", "bank", cash, "x") == false, "cannot deposit more than carried")
Test.assert(call("MoveMoney", 9, "bank", "bank", 1, "x") == false, "same account refused")
Test.assert(call("MoveMoney", 9, "bank", "cash", 100, "withdraw") == true, "withdraw")
Test.assertEq(call("GetMoney", 9, "cash"), cash, "cash back")
