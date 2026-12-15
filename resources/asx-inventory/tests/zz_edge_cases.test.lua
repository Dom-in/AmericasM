-- asx-inventory edge cases: wrong arg types, unloaded player, disconnect mid-action,
-- rate limits, and item/money conservation invariants.
local function pause(seconds)
    local t = os.clock()
    while os.clock() - t < seconds do end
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
local function call(src, name, ...)
    Test.advanceTicks(1, 50)
    local ok, res = Test.awaitCallback(src, name, ...)
    Test.assert(ok, name .. " raised: " .. tostring(res))
    if type(res) == "table" and res.__asxParts ~= nil then
        Test.advanceTicks(2, 50)
        res = Test.callServerExport("asx-inventory", "AsxWirePeek", res.__asxParts)
    end
    return res
end
local function slotOf(id, item)
    local snap = inv("GetInventory", id)
    for _, s in ipairs(snap and snap.slots or {}) do
        if s.item == item then
            return s.slot, s.count
        end
    end
end

Test.advanceTicks(5, 50)
Test.connectPlayer(80, "InvEdge", "cta:0000000000000v80")
Test.connectPlayer(81, "InvUnloaded", "cta:0000000000000v81")
Test.connectPlayer(82, "InvDrop", "cta:0000000000000v82")
Test.advanceTicks(1, 50)

local okA, cidA = core("CreateCharacter", 80, { firstname = "Inva", lastname = "Edge", dob = "1991-01-01", sex = "f", height = 170, slot = 1 })
local okB, cidB = core("CreateCharacter", 82, { firstname = "Invb", lastname = "Drop", dob = "1991-02-02", sex = "m", height = 180, slot = 1 })
Test.assert(okA and core("LoadCharacter", 80, cidA) == true, "80 loaded")
Test.assert(okB and core("LoadCharacter", 82, cidB) == true, "82 loaded")
Test.advanceTicks(1, 50)

local pA, pB = inv("PlayerInventoryId", 80), inv("PlayerInventoryId", 82)
local stash = "stash:edge80"
Test.assert(inv("RegisterContainer", stash, "stash", "Edge Stash", 10, 10000) == true, "stash created")
Test.assert(inv("AddItem", pA, "bread", 5) == true, "seed 5 bread")
Test.advanceTicks(1, 50)

-- 1. Wrong argument types on exports.
local badNums = table.pack(nil, "abc", "", "1.5", 1.5, 0, -5, 0 / 0, 1 / 0, -1 / 0, 2000000000, {})
for i = 1, badNums.n do
    local v = badNums[i]
    Test.assert(inv("AddItem", pA, "bread", v) == false, "AddItem rejects count=" .. tostring(v))
    Test.assert(inv("RemoveItem", pA, "bread", v) == false, "RemoveItem rejects count=" .. tostring(v))
    Test.assert(inv("CanCarry", pA, "bread", v) == false, "CanCarry rejects count=" .. tostring(v))
    Test.assert(inv("BuyItem", 80, "water", v, 10, "cash", "test") == false, "BuyItem rejects count=" .. tostring(v))
    Test.assert(inv("SellItem", 80, "bread", v, 10, "cash", "test") == false, "SellItem rejects count=" .. tostring(v))
end
for i = 1, badNums.n do
    local v = badNums[i]
    Test.assert(inv("BuyItem", 80, "water", 1, v, "cash", "test") == false, "BuyItem rejects price=" .. tostring(v))
    Test.assert(inv("SellItem", 80, "bread", 1, v, "cash", "test") == false, "SellItem rejects price=" .. tostring(v))
end
Test.assert(inv("AddItem", nil, "bread", 1) == false, "AddItem nil id")
Test.assert(inv("AddItem", "x", "bread", 1) == false, "AddItem short id")
Test.assert(inv("AddItem", "bad id!", "bread", 1) == false, "AddItem bad chars")
Test.assert(inv("AddItem", pA, nil, 1) == false, "AddItem nil item")
Test.assert(inv("AddItem", pA, 123, 1) == false, "AddItem numeric item")
Test.assert(inv("AddItem", pA, "bread", 1, "bad_meta") == false, "AddItem non-table metadata")
Test.assert(inv("AddItem", pA, "bread", 1, { big = string.rep("x", 3000) }) == false, "AddItem oversized metadata")
Test.assert(inv("RegisterContainer", "stash:bad1", "player", "No", 5, 1000) == false, "RegisterContainer player kind refused")
Test.assert(inv("RegisterContainer", "stash:bad2", "alien", "No", 5, 1000) == false, "RegisterContainer unknown kind")
Test.assert(inv("RegisterContainer", "stash:bad3", "stash", nil, 5, 1000) == false, "RegisterContainer nil label")
Test.assert(inv("RegisterContainer", "stash:bad4", "stash", "No", 1.5, 1000) == false, "RegisterContainer float slots")
Test.assert(inv("RegisterContainer", "stash:bad5", "stash", "No", 5, -1) == false, "RegisterContainer negative weight")
Test.assert(inv("RegisterContainer", "stash:bad6", "stash", "No", 5, 1.5) == false, "RegisterContainer float weight")
Test.assertEq(inv("GetInventory", nil), nil, "GetInventory nil")
Test.assertEq(inv("GetItemCount", nil, "bread"), 0, "GetItemCount nil")
Test.advanceTicks(1, 50)

-- 2. Wrong argument types on asx:inventory:move and asx:inventory:use.
local breadSlot = slotOf(pA, "bread")
Test.assert(breadSlot ~= nil, "bread slot found")
pause(1.5)
local badSlots = table.pack(nil, "abc", 0, -1, 1.5, 999)
for i = 1, badSlots.n do
    local badSlot = badSlots[i]
    pause(0.2)
    Test.assert(call(80, "asx:inventory:move", pA, badSlot, pA, 20, 1).ok == false, "move rejects fromSlot=" .. tostring(badSlot))
    pause(0.2)
    Test.assert(call(80, "asx:inventory:move", pA, breadSlot, pA, badSlot, 1).ok == false, "move rejects toSlot=" .. tostring(badSlot))
end
-- Invalid explicit move count n must be refused, NOT silently move the entire stack!
for _, badN in ipairs({ "abc", 0, -5, 1.5, 0 / 0, 1 / 0, 99 }) do
    pause(0.2)
    local rm = call(80, "asx:inventory:move", pA, breadSlot, pA, 25, badN)
    Test.assert(rm.ok == false, "move rejects explicit bad n=" .. tostring(badN))
end
Test.assertEq(inv("GetItemCount", pA, "bread"), 5, "bread conserved after bad move args")
local sNow, cNow = slotOf(pA, "bread")
Test.assertEq(sNow, breadSlot, "bread did not move on bad n")
Test.assertEq(cNow, 5, "bread stack size untouched")

for i = 1, badSlots.n do
    local badSlot = badSlots[i]
    pause(0.6)
    Test.assert(call(80, "asx:inventory:use", badSlot).ok == false, "use rejects slot=" .. tostring(badSlot))
end

-- 3. Unloaded player (81).
Test.assertEq(inv("PlayerInventoryId", 81), nil, "unloaded has no pockets")
Test.assertEq(call(81, "asx:inventory:get"), nil, "unloaded get returns nil")
Test.assert(call(81, "asx:inventory:move", pA, breadSlot, pA, 20, 1).ok == false, "unloaded move refused")
Test.assert(call(81, "asx:inventory:use", 1).ok == false, "unloaded use refused")
Test.assert(call(81, "asx:inventory:trunk").ok == false, "unloaded trunk refused")
Test.assert(inv("OpenContainer", 81, stash) == false, "unloaded OpenContainer refused")
Test.assert(inv("OpenPockets", 81, 80) == false, "unloaded OpenPockets refused")
Test.assert(inv("BuyItem", 81, "water", 1, 5, "cash", "x") == false, "unloaded BuyItem refused")
Test.assert(inv("SellItem", 81, "water", 1, 5, "cash", "x") == false, "unloaded SellItem refused")

-- 4. Disconnect mid-action: open container + armed weapon cleared; items conserved across reload.
Test.advanceTicks(1, 50)
Test.assert(inv("AddItem", pB, "weapon_pistol", 1) == true, "pistol for 82")
Test.assert(inv("AddItem", pB, "bread", 4) == true, "bread for 82")
Test.assert(inv("OpenContainer", 82, stash) == true, "stash opened for 82")
local bBreadSlot = slotOf(pB, "bread")
pause(0.5)
Test.assert(call(82, "asx:inventory:move", pB, bBreadSlot, stash, 1, 2).ok == true, "moved 2 bread to stash")
Test.callServerExport("asx-core", "AsxEngineEmit", "playerDropped", 82, "disconnected")
Test.advanceTicks(2, 50)
Test.assertEq(#Test.callServerExport("asx-inventory", "ArmedWeapons", 82), 0, "armed weapons cleared on drop")
Test.assert(call(82, "asx:inventory:move", stash, 1, pB, 10, 1).ok == false, "cannot move from stash after drop")
Test.assert(core("LoadCharacter", 82, cidB) == true, "82 reloaded")
Test.advanceTicks(2, 50)
Test.assertEq(inv("GetItemCount", pB, "bread") + inv("GetItemCount", stash, "bread"), 4, "bread conserved across disconnect")
Test.assertEq(inv("GetItemCount", pB, "weapon_pistol"), 1, "pistol conserved across disconnect")

-- 5. Rate limits on move (10/8s) and use (4/2s) and trunk (3/2s).
pause(1.5)
local hitMove = false
for _ = 1, 14 do
    local rm = call(80, "asx:inventory:move", pA, breadSlot, pA, breadSlot)
    if not rm.ok and rm.error == "slow down" then
        hitMove = true
        break
    end
end
Test.assert(hitMove == true, "inventory move throttle triggered")

pause(2.1)
local hitUse = false
for _ = 1, 8 do
    local ru = call(80, "asx:inventory:use", 40)
    if not ru.ok and ru.error == "slow down" then
        hitUse = true
        break
    end
end
Test.assert(hitUse == true, "inventory use throttle triggered")

pause(2.1)
local hitTrunk = false
for _ = 1, 6 do
    local rt = call(80, "asx:inventory:trunk")
    if not rt.ok and rt.error == "slow down" then
        hitTrunk = true
        break
    end
end
Test.assert(hitTrunk == true, "inventory trunk throttle triggered")

-- 6. Conservation invariants on BuyItem/SellItem failures.
Test.advanceTicks(1, 50)
local cash0 = core("GetMoney", 80, "cash")
local water0 = inv("GetItemCount", pA, "water")
Test.assert(inv("BuyItem", 80, "water", 1, cash0 + 100, "cash", "too_much") == false, "overdraft BuyItem refused")
Test.assert(inv("BuyItem", 80, "repairkit", 15, 1, "cash", "too_heavy") == false, "overweight BuyItem refused")
Test.assert(inv("SellItem", 80, "water", water0 + 1, 10, "cash", "not_owned") == false, "short SellItem refused")
Test.assertEq(core("GetMoney", 80, "cash"), cash0, "cash conserved after failed trades")
Test.assertEq(inv("GetItemCount", pA, "water"), water0, "water conserved after failed trades")
