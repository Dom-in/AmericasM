-- Torture: many moves of the same items in flight at once, in both directions, and a logout in
-- the middle. Nothing may be created or lost, and memory must match the database.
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
local function pause(seconds)
    local t = os.clock()
    while os.clock() - t < seconds do end
end
local function db(id, item)
    return Test.callServerExport("asx-integration", "DbItemCount", id, item)
end
local function slotOf(id, item)
    for _, s in ipairs(inv("GetInventory", id).slots) do
        if s.item == item then
            return s.slot
        end
    end
end
local function burst(calls)
    pause(1.6) -- the move rate limit counts CPU seconds
    Test.callClientExport("asx-integration", "Burst", calls)
    Test.advanceTicks(40, 50)
    return Test.callClientExport("asx-integration", "BurstResults")
end

Test.advanceTicks(30, 50)
Test.connectPlayer(1, "Torture", "cta:00000000000000c9")
core("UnloadCharacter", 1, "switch")
local _, cid = core("CreateCharacter", 1, { firstname = "Tor", lastname = "Ture", dob = "1990-01-01", sex = "x", height = 175, slot = 1 })
Test.assert(core("LoadCharacter", 1, cid) == true, "loaded")
local pockets = inv("PlayerInventoryId", 1)
local stash = "stash:torture"
Test.assert(inv("RegisterContainer", stash, "stash", "Torture", 30, 1000000) == true, "stash")
Test.assert(inv("AddItem", pockets, "bread", 10) == true, "ten bread")
local start = inv("GetItemCount", pockets, "bread")
local function total()
    return inv("GetItemCount", pockets, "bread") + inv("GetItemCount", stash, "bread")
end
local function dbTotal()
    return db(pockets, "bread") + db(stash, "bread")
end

-- 1. Twelve one-at-a-time moves of the same stack, all in flight together.
Test.assert(inv("OpenContainer", 1, stash) == true, "stash open")
local from = slotOf(pockets, "bread")
local calls = {}
for i = 1, 12 do
    calls[i] = { "asx:inventory:move", { pockets, from, stash, 1, 1 } }
end
local res = burst(calls)
local okCount = 0
for i = 1, 12 do
    if res[i] and res[i].ok then
        okCount = okCount + 1
    end
end
print(("[torture] burst of 12: %d accepted"):format(okCount))
Test.assert(okCount >= 1, "the burst reached the server")
Test.assertEq(total(), start, "no bread made or lost by a burst")
Test.assertEq(inv("GetItemCount", stash, "bread"), okCount, "each accepted move moved exactly one")
Test.assertEq(dbTotal(), start, "database agrees")
Test.assertEq(db(stash, "bread"), inv("GetItemCount", stash, "bread"), "stash memory matches the database")

-- 2. Both directions at once.
calls = {}
local back = slotOf(stash, "bread")
from = slotOf(pockets, "bread")
for i = 1, 10 do
    if i % 2 == 0 then
        calls[i] = { "asx:inventory:move", { stash, back, pockets, 20, 1 } }
    else
        calls[i] = { "asx:inventory:move", { pockets, from, stash, 2, 1 } }
    end
end
res = burst(calls)
local replies = 0
for i = 1, 10 do
    replies = replies + (res[i] and 1 or 0)
end
Test.assertEq(replies, 10, "every request in the two-way burst got a reply")
Test.assertEq(total(), start, "two-way burst conserves bread")
Test.assertEq(dbTotal(), start, "database agrees after the two-way burst")
Test.assertEq(db(pockets, "bread"), inv("GetItemCount", pockets, "bread"), "pockets memory matches the database")

-- 3. Logout in the middle of a burst, then back in.
calls = {}
from = slotOf(pockets, "bread")
for i = 1, 10 do
    calls[i] = { "asx:inventory:move", { pockets, from, stash, 3, 1 } }
end
pause(1.6)
Test.callClientExport("asx-integration", "Burst", calls)
Test.advanceTicks(1, 50)
core("UnloadCharacter", 1, "switch")
Test.advanceTicks(40, 50)
Test.assertEq(dbTotal(), start, "database conserves bread across the logout")
Test.assert(core("LoadCharacter", 1, cid) == true, "back in")
Test.advanceTicks(2, 50)
Test.assertEq(total(), start, "memory conserves bread across the logout")
Test.assertEq(db(pockets, "bread"), inv("GetItemCount", pockets, "bread"), "pockets match the database after the logout")
Test.assertEq(db(stash, "bread"), inv("GetItemCount", stash, "bread"), "stash matches the database after the logout")

-- 3b. Disconnect in the middle of a burst: the character is saved and nothing is lost.
calls = {}
from = slotOf(pockets, "bread")
for i = 1, 10 do
    calls[i] = { "asx:inventory:move", { pockets, from, stash, 2, 1 } }
end
pause(1.6)
Test.callClientExport("asx-integration", "Burst", calls)
Test.advanceTicks(1, 50)
Test.callServerExport("asx-integration", "Drop", 1)
Test.advanceTicks(40, 50)
Test.assert(core("IsPlayerLoaded", 1) == false, "dropped player unloaded")
Test.assertEq(dbTotal(), start, "database conserves bread across the disconnect")
Test.assert(core("LoadCharacter", 1, cid) == true, "back in after the disconnect")
Test.advanceTicks(2, 50)
Test.assertEq(total(), start, "memory conserves bread across the disconnect")
Test.assertEq(db(pockets, "bread"), inv("GetItemCount", pockets, "bread"), "pockets match the database after the disconnect")

-- 4. Money: eight back-to-back transfers of a quarter-plus each never overdraw the account.
Test.connectPlayer(41, "Payee", "cta:00000000000000ca")
local _, payee = core("CreateCharacter", 41, { firstname = "Pay", lastname = "Ee", dob = "1990-01-01", sex = "x", height = 175, slot = 1 })
core("LoadCharacter", 41, payee)
local cash = core("GetMoney", 1, "cash")
local results = {}
for i = 1, 8 do
    results[i] = { core("TransferMoney", 1, payee, "cash", math.floor(cash / 4) + 1, "spam") }
end
local paid = 0
for _, r in ipairs(results) do
    if r[1] then
        paid = paid + 1
    end
end
print(("[torture] transfers: %d of 8 paid"):format(paid))
Test.assert(paid >= 1 and paid <= 3, "at most three transfers of a quarter-plus fit: " .. paid)
Test.assert(core("GetMoney", 1, "cash") >= 0, "never below zero")

-- A big reply asked for by another resource (here asx-integration asks asx-inventory) is put
-- back together from the parts of the resource that sent it. In the game this failed: the
-- parts were fetched from the asking resource instead.
pockets = inv("PlayerInventoryId", 1)
for _, item in ipairs({ "water", "phone", "radio", "bandage", "lockpick", "fish", "stone", "iron_ore", "pickaxe", "fishing_rod" }) do
    inv("AddItem", pockets, item, 1)
    Test.advanceTicks(1, 50)
end
local raw = { Test.awaitCallback(1, "asx:inventory:get") }
Test.assert(raw[1] and type(raw[2]) == "table" and raw[2].__asxParts ~= nil, "the inventory is a split reply: " .. tostring(raw[1]) .. " " .. tostring(raw[2]) .. " " .. (type(raw[2]) == "table" and tostring(Test.callServerExport("asx-integration", "WireSize", raw[2])) or ""))
Test.assertEq(raw[2].from, "asx-inventory", "the marker names the sender")
local got = burst({ { "asx:inventory:get" } })
Test.assert(type(got[1]) == "table" and type(got[1].player) == "table", "the whole inventory arrives in another resource: " .. tostring(got[1] and got[1].error))
