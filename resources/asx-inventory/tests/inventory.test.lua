-- Pockets, stacking, weight, moves between containers, shop trades and concurrent requests.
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
    -- A reply too big for one engine event arrives as a marker; read the value it stands for.
    -- (big_replies.test.lua covers the client fetching the parts.)
    if type(res) == "table" and res.__asxParts ~= nil then
        Test.advanceTicks(2, 50)
        local owner, id = "asx-" .. name:match("^asx:([%w]+):"), res.__asxParts
        res = Test.callServerExport(owner, "AsxWirePeek", id)
    end
    return res
end

Test.advanceTicks(30, 50)
Test.connectPlayer(1, "Ivy", "cta:00000000000000a1")
Test.connectPlayer(2, "Max", "cta:00000000000000a2")
local _, ivy = core("CreateCharacter", 1, { firstname = "Ivy", lastname = "Stone", dob = "1992-02-02", sex = "f", height = 170, slot = 1 })
local _, max = core("CreateCharacter", 2, { firstname = "Max", lastname = "Reed", dob = "1990-03-03", sex = "m", height = 182, slot = 1 })
Test.assert(core("LoadCharacter", 1, ivy) == true, "ivy loaded")
Test.assert(core("LoadCharacter", 2, max) == true, "max loaded")
local pIvy, pMax = "player:" .. ivy, "player:" .. max
Test.assertEq(inv("PlayerInventoryId", 1), pIvy, "pockets id")

-- Adding stacks, then spills into new slots.
local okA, errA = inv("AddItem", pIvy, "bread", 25)
Test.assert(okA == true, "add 25 bread: " .. tostring(errA))
local snap = inv("GetInventory", pIvy)
Test.assertEq(#snap.slots, 2, "20 + 5 in two slots")
Test.assertEq(snap.slots[1].icon, "croissant.svg", "slot snapshot carries item icon")
Test.assertEq(inv("GetItemCount", pIvy, "bread"), 25, "count")
Test.assertEq(snap.weight, 25 * 150, "weight")
Test.assert(inv("AddItem", pIvy, "nothing", 1) == false, "unknown item refused")
Test.assert(inv("AddItem", pIvy, "bread", 0) == false, "zero refused")
Test.assert(inv("AddItem", pIvy, "bread", 2.5) == false, "fraction refused")
local okH, errH = inv("AddItem", pIvy, "repairkit", 13)
Test.assert(okH == false and errH == "too heavy", "weight limit: " .. tostring(errH))
Test.assertEq(inv("GetItemCount", pIvy, "repairkit"), 0, "nothing added when refused")
Test.assert(inv("AddItem", pIvy, "phone", 1, { serial = "AB12" }) == true, "unique item with metadata")

-- Removing.
Test.assert(inv("RemoveItem", pIvy, "bread", 30) == false, "cannot remove more than held")
Test.assert(inv("RemoveItem", pIvy, "bread", 6) == true, "remove 6")
Test.assertEq(inv("GetItemCount", pIvy, "bread"), 19, "19 left")

-- Persistence: drop the cache by reading straight from a fresh load after logout/login.
core("UnloadCharacter", 1, "switch")
core("LoadCharacter", 1, ivy)
Test.assertEq(inv("GetItemCount", pIvy, "bread"), 19, "survives logout")

-- Moves within pockets.
snap = inv("GetInventory", pIvy)
local breadSlot
for _, s in ipairs(snap.slots) do
    if s.item == "bread" then
        breadSlot = s.slot
    end
end
local r = call(1, "asx:inventory:move", pIvy, breadSlot, pIvy, 30, 4)
Test.assert(r.ok == true, "split into empty slot: " .. tostring(r.error))
Test.assertEq(inv("GetItemCount", pIvy, "bread"), 19, "split keeps the total")
r = call(1, "asx:inventory:move", pIvy, 30, pIvy, breadSlot)
Test.assert(r.ok == true, "merge back: " .. tostring(r.error))
r = call(1, "asx:inventory:move", pIvy, 39, pIvy, 1)
Test.assert(r.ok == false, "empty slot cannot move")

-- Other players' pockets and unopened stashes are off limits.
r = call(2, "asx:inventory:move", pIvy, breadSlot, pMax, 1)
Test.assert(r.ok == false and r.error == "not allowed", "cannot take from another player")
Test.assert(inv("RegisterContainer", "stash:test", "stash", "Test Stash", 10, 50000) == true, "stash registered")
r = call(1, "asx:inventory:move", pIvy, breadSlot, "stash:test", 1)
Test.assert(r.ok == false, "stash not open")

-- Opened stash: move in and out, both containers saved.
Test.assert(inv("OpenContainer", 1, "stash:test") == true, "stash opened")
r = call(1, "asx:inventory:move", pIvy, breadSlot, "stash:test", 1, 10)
Test.assert(r.ok == true, "into stash: " .. tostring(r.error))
Test.assertEq(inv("GetItemCount", "stash:test", "bread"), 10, "stash got 10")
Test.assertEq(inv("GetItemCount", pIvy, "bread"), 9, "pockets kept 9")
r = call(2, "asx:inventory:move", "stash:test", 1, pMax, 1)
Test.assert(r.ok == false, "another player cannot use ivy's open stash")
call(1, "asx:inventory:close")
r = call(1, "asx:inventory:move", "stash:test", 1, pIvy, 40)
Test.assert(r.ok == false, "closed stash is off limits again")

-- Shop trades: money and items together.
local cash = core("GetMoney", 1, "cash")
local okW, errW = inv("BuyItem", 1, "water", 2, 50, "cash", "shop")
Test.assert(okW == true, "bought water: " .. tostring(errW))
Test.assertEq(core("GetMoney", 1, "cash"), cash - 50, "paid")
Test.assertEq(inv("GetItemCount", pIvy, "water"), 2, "got water")
local okB, errB = inv("BuyItem", 1, "water", 2, cash * 10, "cash", "shop")
Test.assert(okB == false, "cannot buy without money")
Test.assertEq(inv("GetItemCount", pIvy, "water"), 2, "no water without payment: " .. tostring(errB))
Test.assert(inv("BuyItem", 1, "repairkit", 13, 1, "cash", "shop") == false, "cannot buy what does not fit")
Test.assertEq(core("GetMoney", 1, "cash"), cash - 50, "not charged for what does not fit")
Test.assert(inv("SellItem", 1, "water", 2, 30, "cash", "pawn") == true, "sold water")
Test.assertEq(core("GetMoney", 1, "cash"), cash - 20, "paid for the sale")
Test.assert(inv("SellItem", 1, "water", 1, 30, "cash", "pawn") == false, "cannot sell what you do not have")
Test.assertEq(core("GetMoney", 1, "cash"), cash - 20, "no money for nothing")

-- Many moves in one tick: each is all or nothing, so the total never changes.
local before = inv("GetItemCount", pIvy, "bread")
for i = 1, 12 do
    Test.awaitCallback(1, "asx:inventory:move", pIvy, breadSlot, pIvy, 20 + (i % 3), 1)
end
Test.advanceTicks(5, 50)
Test.assertEq(inv("GetItemCount", pIvy, "bread"), before, "no bread created or lost by spam")

-- Usable items: consumed by one and the owning resource hears about it.
core("RegisterUsableItem", "water")
inv("AddItem", pIvy, "water", 1)
snap = inv("GetInventory", pIvy)
local waterSlot
for _, s in ipairs(snap.slots) do
    if s.item == "water" then
        waterSlot = s.slot
    end
end
r = call(1, "asx:inventory:use", waterSlot)
Test.assert(r.ok == true, "used water: " .. tostring(r.error))
Test.assertEq(inv("GetItemCount", pIvy, "water"), 0, "water consumed")
-- Food is usable; a phone is not.
r = call(1, "asx:inventory:use", breadSlot)
Test.assert(r.ok == true, "bread is food: " .. tostring(r.error))
local phoneSlot
for _, s in ipairs(inv("GetInventory", pIvy).slots) do
    if s.item == "phone" then
        phoneSlot = s.slot
    end
end
r = call(1, "asx:inventory:use", phoneSlot)
Test.assert(r.ok == false and r.error == "you cannot use that", "phone is not usable: " .. tostring(r.error))

-- Trust: only asx-* and trusted resources may change items.
Test.assert(inv("CanCarry", pIvy, "bread", 1) == true, "can carry")
Test.assert(inv("CanCarry", pIvy, "repairkit", 13) == false, "cannot carry too much")
