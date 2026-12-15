-- asx-core edge cases: wrong argument types, unloaded player, disconnect mid-action,
-- DB per-tick budget throttle, and money conservation invariants.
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

Test.advanceTicks(5, 50)
Test.connectPlayer(80, "EdgeA", "cta:00000000000000e8")
Test.connectPlayer(81, "Unloaded", "cta:00000000000000e9")
Test.connectPlayer(82, "Dropper", "cta:00000000000000ea")
Test.advanceTicks(1, 50)

local okA, cidA = call("CreateCharacter", 80, { firstname = "Edge", lastname = "Alpha", dob = "1990-01-01", sex = "m", height = 180, slot = 1 })
Test.assert(okA == true, "created EdgeA: " .. tostring(cidA))
Test.assert(call("LoadCharacter", 80, cidA) == true, "loaded EdgeA")
Test.advanceTicks(1, 50)

local okB, cidB = call("CreateCharacter", 82, { firstname = "Drop", lastname = "Beta", dob = "1991-02-02", sex = "f", height = 165, slot = 1 })
Test.assert(okB == true, "created DropB: " .. tostring(cidB))
Test.assert(call("LoadCharacter", 82, cidB) == true, "loaded DropB")
Test.advanceTicks(1, 50)

-- 1. Wrong argument types (strings for numbers, floats for integers, nil, negative/NaN/overflow).
local badAmounts = table.pack(nil, "abc", "", "1.5", 1.5, -1, -500, 0, 0 / 0, 1 / 0, -1 / 0, 2000000000, {})
local cashA0, bankA0 = call("GetMoney", 80, "cash"), call("GetMoney", 80, "bank")
local cashB0, bankB0 = call("GetMoney", 82, "cash"), call("GetMoney", 82, "bank")
Test.assert(call("AddSocietyMoney", "police", 500, "seed") == true, "seed police society")
local soc0 = call("GetSocietyMoney", "police")
Test.advanceTicks(1, 50)

for i = 1, badAmounts.n do
    local v = badAmounts[i]
    Test.assert(call("AddMoney", 80, "cash", v) == false, "AddMoney rejects " .. tostring(v))
    Test.assert(call("RemoveMoney", 80, "cash", v) == false, "RemoveMoney rejects " .. tostring(v))
    Test.assert(call("MoveMoney", 80, "cash", "bank", v) == false, "MoveMoney rejects " .. tostring(v))
    Test.assert(call("TransferMoney", 80, cidB, "bank", v) == false, "TransferMoney rejects " .. tostring(v))
    Test.assert(call("SocietyDeposit", 80, "police", "bank", v) == false, "SocietyDeposit rejects " .. tostring(v))
    Test.assert(call("SocietyWithdraw", 80, "police", "bank", v) == false, "SocietyWithdraw rejects " .. tostring(v))
    Test.assert(call("AddSocietyMoney", "police", v) == false, "AddSocietyMoney rejects " .. tostring(v))
    Test.assert(call("RemoveSocietyMoney", "police", v) == false, "RemoveSocietyMoney rejects " .. tostring(v))
end
Test.advanceTicks(1, 50)

local badSet = table.pack(nil, "abc", 1.5, -1, 0 / 0, 1 / 0, 2000000000)
for i = 1, badSet.n do
    local v = badSet[i]
    Test.assert(call("SetMoney", 80, "cash", v) == false, "SetMoney rejects " .. tostring(v))
end
Test.assert(call("ChangeMoneyWith", 80, "cash", 0, "x", {}) == false, "ChangeMoneyWith rejects 0")
Test.assert(call("ChangeMoneyWith", 80, "cash", 1.5, "x", {}) == false, "ChangeMoneyWith rejects float")
Test.assert(call("ChangeMoneyWith", 80, "cash", "abc", "x", {}) == false, "ChangeMoneyWith rejects string")
Test.assert(call("ChangeMoneyWith", 80, "cash", 0 / 0, "x", {}) == false, "ChangeMoneyWith rejects NaN")
Test.assert(call("ChangeMoneyWith", 80, "cash", 10, "x", "not_table") == false, "ChangeMoneyWith rejects non-table steps")

-- Invalid accounts, societies, jobs, grades, metadata, skins, character args.
Test.assert(call("AddMoney", 80, nil, 10) == false, "AddMoney nil account")
Test.assert(call("AddMoney", 80, 123, 10) == false, "AddMoney numeric account")
Test.assert(call("MoveMoney", 80, "cash", "gold", 10) == false, "MoveMoney bad target account")
Test.assert(call("AddSocietyMoney", nil, 10) == false, "AddSocietyMoney nil society")
Test.assert(call("AddSocietyMoney", 123, 10) == false, "AddSocietyMoney numeric society")
Test.assert(call("SetJob", 80, nil, 0) == false, "SetJob nil job")
Test.assert(call("SetJob", 80, 123, 0) == false, "SetJob numeric job")
Test.assert(call("SetJob", 80, "police", 1.5) == false, "SetJob float grade")
Test.assert(call("SetJob", 80, "police", "abc") == false, "SetJob string grade")
Test.assert(call("SetJob", 80, "police", -1) == false, "SetJob negative grade")
Test.assert(call("SetJobByCitizenId", nil, "police", 0) == false, "SetJobByCitizenId nil cid")
Test.assert(call("SetJobByCitizenId", cidA, "police", 1.5) == false, "SetJobByCitizenId float grade")
Test.assert(call("SetMetadata", 80, nil, 1) == false, "SetMetadata nil key")
Test.assert(call("SetMetadata", 80, 123, 1) == false, "SetMetadata numeric key")
Test.assert(call("SetMetadata", 80, string.rep("a", 33), 1) == false, "SetMetadata long key")
Test.assert(call("SetMetadata", 80, "big", string.rep("x", 9000)) == false, "SetMetadata oversized value")
Test.assert(call("RegisterUsableItem", nil) == false, "RegisterUsableItem nil")
Test.assert(call("RegisterUsableItem", 123) == false, "RegisterUsableItem number")
Test.assert(call("RegisterUsableItem", "bad item!") == false, "RegisterUsableItem invalid chars")
Test.assert(call("SetSkin", 80, nil) == false, "SetSkin nil")
Test.assert(call("SetSkin", 80, "bad") == false, "SetSkin string")
Test.assert(call("SetSkin", 80, {}) == false, "SetSkin empty table")
Test.assert(call("CreateCharacter", 80, nil) == false, "CreateCharacter nil data")
Test.assert(call("CreateCharacter", 80, "bad") == false, "CreateCharacter string data")
Test.assert(call("CreateCharacter", 80, { firstname = "Ok", lastname = "Name", dob = "1990-01-01", sex = "m", height = 175.5, slot = 2 }) == false, "CreateCharacter float height")
Test.assert(call("CreateCharacter", 80, { firstname = "Ok", lastname = "Name", dob = "1990-01-01", sex = "m", height = 175, slot = 2.5 }) == false, "CreateCharacter float slot")
Test.assert(call("CreateCharacter", 80, { firstname = "Ok", lastname = "Name", dob = "1990-01-01", sex = "m", height = 175, slot = "two" }) == false, "CreateCharacter string slot")
Test.assert(call("LoadCharacter", nil, cidA) == false, "LoadCharacter nil src must not error")
Test.assert(call("LoadCharacter", "abc", cidA) == false, "LoadCharacter string src")
Test.assert(call("LoadCharacter", 1.5, cidA) == false, "LoadCharacter float src")
Test.assert(call("LoadCharacter", -1, cidA) == false, "LoadCharacter negative src")
Test.assert(call("LoadCharacter", 80, nil) == false, "LoadCharacter nil cid")
Test.assert(call("LoadCharacter", 80, 123) == false, "LoadCharacter numeric cid")
Test.assert(call("DeleteCharacter", 80, nil) == false, "DeleteCharacter nil cid")
Test.assert(call("DeleteCharacter", 80, 123) == false, "DeleteCharacter numeric cid")
Test.assertEq(#call("GetLedger", nil, 10), 0, "GetLedger nil account")
Test.assertEq(#call("GetLedger", 123, 10), 0, "GetLedger numeric account")
Test.advanceTicks(1, 50)

-- Conservation check after all invalid calls: zero money created or lost.
Test.assertEq(call("GetMoney", 80, "cash"), cashA0, "EdgeA cash unchanged")
Test.assertEq(call("GetMoney", 80, "bank"), bankA0, "EdgeA bank unchanged")
Test.assertEq(call("GetMoney", 82, "cash"), cashB0, "DropB cash unchanged")
Test.assertEq(call("GetMoney", 82, "bank"), bankB0, "DropB bank unchanged")
Test.assertEq(call("GetSocietyMoney", "police"), soc0, "police society unchanged")

-- 2. Unloaded player (81 is connected but has no character loaded).
Test.assertEq(call("IsPlayerLoaded", 81), false, "81 not loaded")
Test.assertEq(call("GetPlayerData", 81), nil, "81 no player data")
Test.assertEq(call("GetMoney", 81, "cash"), nil, "81 no cash")
Test.assertEq(call("GetGroup", 81), nil, "81 no group")
Test.assertEq(call("GetMetadata", 81, "hunger"), nil, "81 no metadata")
Test.assert(call("AddMoney", 81, "cash", 10) == false, "unloaded AddMoney refused")
Test.assert(call("RemoveMoney", 81, "cash", 10) == false, "unloaded RemoveMoney refused")
Test.assert(call("SetMoney", 81, "cash", 10) == false, "unloaded SetMoney refused")
Test.assert(call("MoveMoney", 81, "cash", "bank", 10) == false, "unloaded MoveMoney refused")
Test.assert(call("TransferMoney", 81, cidA, "bank", 10) == false, "unloaded TransferMoney refused")
Test.assert(call("SocietyDeposit", 81, "police", "bank", 10) == false, "unloaded SocietyDeposit refused")
Test.assert(call("SocietyWithdraw", 81, "police", "bank", 10) == false, "unloaded SocietyWithdraw refused")
Test.assert(call("SetJob", 81, "police", 1) == false, "unloaded SetJob refused")
Test.assert(call("SetDuty", 81, true) == false, "unloaded SetDuty refused")
Test.assert(call("SetMetadata", 81, "k", 1) == false, "unloaded SetMetadata refused")
Test.assert(call("SetSkin", 81, { hair = 1 }) == false, "unloaded SetSkin refused")
Test.assert(call("UnloadCharacter", 81) == false, "unloaded UnloadCharacter refused")
Test.assert(call("SavePlayer", 81) == false, "unloaded SavePlayer refused")
Test.assert(call("UseItem", 81, "bread") == false, "unloaded UseItem refused")

-- 3. Conservation across transfers, society moves, and partial SQL failure.
local function totalMoney()
    return call("GetMoney", 80, "cash") + call("GetMoney", 80, "bank")
        + call("GetMoney", 82, "cash") + call("GetMoney", 82, "bank")
        + call("GetSocietyMoney", "police")
end
local sum0 = totalMoney()
Test.advanceTicks(1, 50)
Test.assert(call("MoveMoney", 80, "cash", "bank", 100, "dep") == true, "move cash->bank")
Test.assertEq(totalMoney(), sum0, "sum conserved after MoveMoney")
Test.assert(call("TransferMoney", 80, cidB, "bank", 200, "pay") == true, "transfer A->B")
Test.assertEq(totalMoney(), sum0, "sum conserved after TransferMoney")
Test.assert(call("SocietyDeposit", 82, "police", "bank", 150, "fine") == true, "B->police")
Test.assertEq(totalMoney(), sum0, "sum conserved after SocietyDeposit")
Test.assert(call("SocietyWithdraw", 80, "police", "bank", 150, "bonus") == true, "police->A")
Test.assertEq(totalMoney(), sum0, "sum conserved after SocietyWithdraw")
Test.advanceTicks(1, 50)
-- Partial SQL error in ChangeMoneyWith must rollback the money change completely.
local invA = "player:" .. cidA
local dup = { query = "INSERT INTO asx_inventory (inv_id, slot, item, count) VALUES (?, ?, ?, ?)", values = { invA, 5, "bread", 1 } }
Test.assert(call("ChangeMoneyWith", 80, "cash", -50, "atomic", { dup, dup }) == false, "duplicate PK rolls back tx")
Test.assertEq(totalMoney(), sum0, "sum conserved after rolled-back ChangeMoneyWith")

-- 4. Disconnect mid-action: DropB disconnects, state saved, post-drop mutations refused, reload intact.
Test.advanceTicks(1, 50)
Test.assert(call("SetMetadata", 82, "marker", "keepme") == true, "set metadata before drop")
local bBankBefore = call("GetMoney", 82, "bank")
Test.callServerExport("asx-core", "AsxEngineEmit", "playerDropped", 82, "disconnected")
Test.advanceTicks(2, 50)
Test.assertEq(call("IsPlayerLoaded", 82), false, "DropB unloaded on disconnect")
Test.assert(call("AddMoney", 82, "bank", 500) == false, "cannot credit disconnected player")
-- Transfer to offline DropB still works atomically and conserves total!
local aBankBefore = call("GetMoney", 80, "bank")
Test.assert(call("TransferMoney", 80, cidB, "bank", 100, "offline") == true, "transfer to dropped player")
Test.assertEq(call("GetMoney", 80, "bank"), aBankBefore - 100, "sender debited")
Test.advanceTicks(1, 50)
Test.assert(call("LoadCharacter", 82, cidB) == true, "DropB reconnected")
Test.assertEq(call("GetMoney", 82, "bank"), bBankBefore + 100, "DropB kept balance + offline transfer")
Test.assertEq(call("GetMetadata", 82, "marker"), "keepme", "DropB metadata saved on drop")
Test.assertEq(totalMoney(), sum0, "total money conserved across disconnect + offline transfer")

-- 5. Wire callback bad-arg handling + back-to-back transfer burst never overdraws or loses money.
for _, badId in ipairs({ "abc", 1.5, -1, 999999 }) do
    local okW, resW = Test.awaitCallback(80, "asx:wire:asx-core", badId, 1)
    Test.assert(okW == true and type(resW) == "table" and resW.__asxWireError ~= nil, "wire rejects id=" .. tostring(badId))
end
Test.advanceTicks(1, 50)
local sumBurst = totalMoney()
local aBank0 = call("GetMoney", 80, "bank")
local chunk = math.floor(aBank0 / 4) + 1
local paid = 0
for i = 1, 10 do
    local ok, res = call("TransferMoney", 80, cidB, "bank", chunk, "burst" .. i)
    if ok then
        paid = paid + 1
    else
        Test.assertEq(res, "insufficient funds", "refusal after funds exhausted: " .. tostring(res))
    end
end
Test.assert(paid >= 1 and paid <= 3, "at most 3 quarter-plus transfers fit: " .. paid)
Test.assert(call("GetMoney", 80, "bank") >= 0, "sender bank never negative")
Test.assertEq(totalMoney(), sumBurst, "total money strictly conserved across burst")
