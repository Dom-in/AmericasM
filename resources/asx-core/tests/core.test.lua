-- asx-core runtime: characters, money, jobs, metadata and a clean unload, against the real schema.
-- Exports return one value; mutating ones answer { ok, value, error }.
local function call(name, ...)
    local r = Test.callServerExport("asx-core", name, ...)
    if type(r) == "table" and type(r.ok) == "boolean" and (r.value ~= nil or r.error ~= nil or r.ok) then
        if r.ok then
            return true, r.value
        end
        return false, r.error
    end
    return r
end

Test.advanceTicks(30, 50)
Test.assert(call("IsReady") == true, "core ready")
Test.assert(call("GetJobs").police.grades[2].label == "Officer", "jobs seeded with grades")

Test.connectPlayer(1, "Alice", "cta:00000000000000a1")
Test.connectPlayer(2, "Bob", "cta:00000000000000b2")

local list = call("ListCharacters", 1)
Test.assertEq(list.maxSlots, 4, "default slot count")
Test.assertEq(#list.characters, 0, "new identity has no characters")

-- Registration input is validated by the core, not trusted from the interface.
local good = { firstname = "alice", lastname = "o'neil-smith", dob = "1990-04-12", sex = "f", height = 170, slot = 1 }
local bad = {
    { firstname = "A", lastname = "Smith", dob = "1990-04-12", sex = "f", height = 170, slot = 1 },
    { firstname = "Alice", lastname = "Sm1th", dob = "1990-04-12", sex = "f", height = 170, slot = 1 },
    { firstname = "Alice", lastname = "Smith", dob = "1990-02-30", sex = "f", height = 170, slot = 1 },
    { firstname = "Alice", lastname = "Smith", dob = "2020-01-01", sex = "f", height = 170, slot = 1 },
    { firstname = "Alice", lastname = "Smith", dob = "1990-04-12", sex = "q", height = 170, slot = 1 },
    { firstname = "Alice", lastname = "Smith", dob = "1990-04-12", sex = "f", height = 300, slot = 1 },
    { firstname = "Staff", lastname = "Smith", dob = "1990-04-12", sex = "f", height = 170, slot = 1 },
    { firstname = "Alice", lastname = "Smith", dob = "1990-04-12", sex = "f", height = 170, slot = 5 },
}
for i, b in ipairs(bad) do
    Test.assert(call("CreateCharacter", 1, b) == false, "invalid registration #" .. i .. " refused")
end
local ok, aliceId = call("CreateCharacter", 1, good)
Test.assert(ok == true, "character created: " .. tostring(aliceId))
Test.assert(call("CreateCharacter", 1, good) == false, "a used slot is refused")
list = call("ListCharacters", 1)
Test.assertEq(#list.characters, 1, "one character listed")
Test.assertEq(list.characters[1].firstname, "Alice", "first name capitalised")
Test.assertEq(list.characters[1].lastname, "O'neil-Smith", "last name capitalised")

local okB, bobId = call("CreateCharacter", 2, { firstname = "Bob", lastname = "Stone", dob = "1985-11-02", sex = "m", height = 182, slot = 2 })
Test.assert(okB == true, "second identity creates its own character")

-- Load and money.
Test.assert(call("LoadCharacter", 1, bobId) == false, "cannot load someone else's character")
local okL, data = call("LoadCharacter", 1, aliceId)
Test.assert(okL == true, "character loads: " .. tostring(data))
Test.assert(call("LoadCharacter", 1, aliceId) == false, "cannot load twice")
Test.assertEq(data.accounts.cash, 500, "starting cash")
Test.assertEq(data.accounts.bank, 5000, "starting bank")
Test.assertEq(data.job.name, "unemployed", "starting job")

local okA, bal = call("AddMoney", 1, "bank", 100, "test")
Test.assert(okA == true and bal == 5100, "bank credit")
for _, amount in ipairs({ 0, -5, 1.5, 0 / 0, 1 / 0, 2000000000, "abc" }) do
    Test.assert(call("AddMoney", 1, "cash", amount) == false, "amount refused: " .. tostring(amount))
end
Test.assert(call("AddMoney", 1, "gold", 5) == false, "unknown account refused")
local okR, err = call("RemoveMoney", 1, "cash", 501)
Test.assert(okR == false and err == "insufficient funds", "overdraft refused")
Test.assertEq(call("GetMoney", 1, "cash"), 500, "cash unchanged after refused overdraft")
Test.assert(select(2, call("SetMoney", 1, "black_money", 250)) == 250, "set black money")

-- Transfer to an offline character, then check it arrived when that character loads.
local okT, after = call("TransferMoney", 1, bobId, "bank", 1000, "rent")
Test.assert(okT == true and after == 4100, "transfer to offline character")
Test.assert(call("TransferMoney", 1, "NOSUCH01", "bank", 1, "x") == false, "transfer to unknown character refused")
Test.assert(call("TransferMoney", 1, bobId, "bank", 999999, "x") == false, "transfer above balance refused")
local ledger = call("GetLedger", aliceId, 10)
Test.assertEq(#ledger, 2, "two ledger entries for the sender")
Test.assertEq(ledger[1].kind, "transfer_out", "newest entry first")
Test.assertEq(ledger[1].balance_after, 4100, "ledger balance after")

-- Jobs and metadata.
Test.assert(call("SetJob", 1, "police", 1) == true, "job set")
Test.assert(call("SetJob", 1, "police", 9) == false, "missing grade refused")
Test.assert(call("SetJob", 1, "pirate", 0) == false, "unknown job refused")
Test.assert(call("SetDuty", 1, true) == true, "on duty")
Test.assertEq(call("GetPlayerData", 1).job.grade_label, "Officer", "grade label")
Test.assert(call("SetMetadata", 1, "hunger", 42) == true, "metadata set")
Test.assert(call("SetMetadata", 1, "bad key!", 1) == false, "bad metadata key refused")
Test.assertEq(#call("GetPlayers", "job", "police"), 1, "filter players by job")

-- Unload saves and clears; reloading restores everything.
Test.assert(call("DeleteCharacter", 1, aliceId) == false, "loaded character cannot be deleted")
Test.assert(call("UnloadCharacter", 1, "switch") == true, "unload")
Test.assert(call("GetPlayerData", 1) == nil, "nothing left in memory")
Test.assertEq(call("GetMoney", 1, "bank"), nil, "money exports see no character")
local _, again = call("LoadCharacter", 1, aliceId)
Test.assertEq(again.accounts.bank, 4100, "bank persisted")
Test.assertEq(again.accounts.black_money, 250, "black money persisted")
Test.assertEq(again.job.name, "police", "job persisted")
Test.assertEq(again.job.onduty, true, "duty persisted")
Test.assertEq(again.metadata.hunger, 42, "metadata persisted")
Test.assertEq(again.metadata.thirst, 100, "metadata defaults kept")

local _, bob = call("LoadCharacter", 2, bobId)
Test.assertEq(bob.accounts.bank, 6000, "offline transfer arrived")
Test.assertEq(#call("GetLedger", bobId, 10), 1, "recipient ledger entry")

-- Money and items in one transaction: both happen or neither.
local inv = "player:" .. aliceId
local cash0 = call("GetMoney", 1, "cash")
local addItem = { query = "INSERT INTO asx_inventory (inv_id, slot, item, count) VALUES (?, ?, ?, ?)", values = { inv, 1, "bread", 2 } }
Test.assert(call("ChangeMoneyWith", 1, "cash", -10, "shop", { addItem }) == true, "paid with item")
Test.assertEq(call("GetMoney", 1, "cash"), cash0 - 10, "cash taken")
Test.assert(call("ChangeMoneyWith", 1, "cash", -10, "shop", { addItem }) == false, "duplicate slot insert aborts the payment")
Test.assertEq(call("GetMoney", 1, "cash"), cash0 - 10, "no charge when the item write failed")
Test.assert(call("ChangeMoneyWith", 1, "cash", -(cash0 + 1), "shop", { { query = "DELETE FROM asx_inventory WHERE inv_id = ?", values = { inv } } }) == false, "cannot overspend")
Test.assert(call("ChangeMoneyWith", 1, "cash", 5, "x", { { query = "UPDATE asx_characters SET bank = 0", values = {} } }) == false, "only item tables")
Test.assert(call("ChangeMoneyWith", 1, "cash", 5, "x", { { query = "DELETE FROM asx_inventory WHERE 1; DROP TABLE asx_users", values = {} } }) == false, "one statement per step")
Test.assert(call("ChangeMoneyWith", 1, "cash", 10, "sell", { { query = "DELETE FROM asx_inventory WHERE inv_id = ? AND slot = ?", values = { inv, 1 } } }) == true, "sold")
Test.assertEq(call("GetMoney", 1, "cash"), cash0, "paid back")

-- Online transfer updates both in memory.
Test.assert(call("TransferMoney", 2, aliceId, "cash", 100) == true, "online transfer")
Test.assertEq(call("GetMoney", 1, "cash"), 600, "recipient memory updated")

-- Delete cascades.
call("UnloadCharacter", 2, "logout")
Test.assert(call("DeleteCharacter", 1, bobId) == false, "cannot delete another identity's character")
Test.assert(call("DeleteCharacter", 2, bobId) == true, "delete own character")
Test.assertEq(#call("ListCharacters", 2).characters, 0, "character gone")

-- Hunger and thirst fall over time (config decay), never below 0.
call("SetMetadata", 1, "hunger", 50)
call("SetMetadata", 1, "thirst", 1)
Test.advanceTicks(1300, 50)
Test.assertEq(call("GetMetadata", 1, "hunger"), 49, "hunger decayed one interval")
Test.assertEq(call("GetMetadata", 1, "thirst"), 0, "thirst floored at 0")
