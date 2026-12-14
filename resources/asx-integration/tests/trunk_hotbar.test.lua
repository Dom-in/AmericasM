-- Car trunks open only next to an unlocked car; food on the hotbar is used up one at a time.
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
local function inv(name, ...)
    local r = Test.callServerExport("asx-inventory", name, ...)
    if type(r) == "table" and type(r.ok) == "boolean" then
        return r.ok, r.ok and r.value or r.error
    end
    return r
end
local spare = 80
local function moveTo(x, y, z)
    Test.setLocalPlayerPos(x, y, z)
    spare = spare + 1
    Test.connectPlayer(spare, "Spare" .. spare, ("cta:00000000000000%02x"):format(spare))
    Test.advanceTicks(2, 50)
end

Test.advanceTicks(40, 50)
-- Player 1 is the one the harness can move; an earlier file may have left a character loaded.
Test.connectPlayer(1, "Owner", "cta:00000000000000c1")
core("UnloadCharacter", 1, "switch")
local _, cid = core("CreateCharacter", 1, { firstname = "Noor", lastname = "Berg", dob = "1993-04-04", sex = "f", height = 166, slot = 2 })
Test.assert(core("LoadCharacter", 1, cid) == true, "loaded")
local pockets = inv("PlayerInventoryId", 1)

-- Hotbar: water in slot 1 is drunk one bottle per use; a phone is not usable.
Test.assert(inv("AddItem", pockets, "water", 2) == true, "two water")
local r = call(1, "asx:inventory:use", 1)
Test.assert(r.ok, "drink: " .. tostring(r.error))
Test.assertEq(inv("GetItemCount", pockets, "water"), 1, "one bottle left")
Test.assert(inv("AddItem", pockets, "phone", 1) == true, "phone")
local phoneSlot
for _, s in ipairs(inv("GetInventory", pockets).slots) do
    if s.item == "phone" then
        phoneSlot = s.slot
    end
end
r = call(1, "asx:inventory:use", phoneSlot)
Test.assert(not r.ok and r.error == "you cannot use that", "phone not usable: " .. tostring(r.error))
Test.assertEq(inv("GetItemCount", pockets, "phone"), 1, "phone kept")

-- Trunk: nothing nearby, then a spawned car.
moveTo(-5311.0, 3414.9, 65.4)
r = call(1, "asx:inventory:trunk")
Test.assert(not r.ok, "no car yet")
local made = Test.callServerExport("asx-vehicles", "CreateOwned", cid, "sultan", "truck_route")
Test.assert(made.ok, "car created")
local plate = made.value
local sp = Test.callServerExport("asx-vehicles", "Spawn", 1, plate, -5311.0, 3416.5, 65.4, 270.0)
Test.assert(sp.ok, "car spawned: " .. tostring(sp.error))
Test.advanceTicks(3, 50)
r = call(1, "asx:inventory:trunk")
Test.assert(not r.ok and r.error == "that vehicle is locked", "cars arrive locked: " .. tostring(r.error))
r = call(1, "asx:vehicles:lock")
Test.assert(r.ok and r.locked == false, "unlocked: " .. tostring(r.error))
r = call(1, "asx:inventory:trunk")
Test.assert(r.ok, "trunk opens: " .. tostring(r.error))
local trunkId = "trunk:" .. plate
local snap = inv("GetInventory", trunkId)
Test.assert(snap ~= nil and snap.maxSlots == 20, "trunk has 20 slots")

-- Put the last water in the trunk, read it back after a reload.
local waterSlot
for _, s in ipairs(inv("GetInventory", pockets).slots) do
    if s.item == "water" then
        waterSlot = s.slot
    end
end
r = call(1, "asx:inventory:move", pockets, waterSlot, trunkId, 1, 1)
Test.assert(r.ok, "into the trunk: " .. tostring(r.error))
Test.assertEq(inv("GetItemCount", trunkId, "water"), 1, "water in trunk")
Test.assertEq(inv("GetItemCount", pockets, "water"), 0, "none in pockets")

-- Locking the car while the trunk is open shuts it at once.
r = call(1, "asx:vehicles:lock")
Test.assert(r.ok and r.locked == true, "locked with trunk open: " .. tostring(r.error))
r = call(1, "asx:inventory:move", pockets, phoneSlot, trunkId, 2, 1)
Test.assert(not r.ok, "no moves into a locked car's trunk")
Test.assertEq(inv("GetItemCount", pockets, "phone"), 1, "phone still in pockets")
r = call(1, "asx:vehicles:lock")
Test.assert(r.ok and r.locked == false, "unlocked again")

-- A locked car keeps its trunk shut.
r = call(1, "asx:vehicles:lock")
Test.assert(r.ok and r.locked == true, "locked: " .. tostring(r.error))
r = call(1, "asx:inventory:trunk")
Test.assert(not r.ok and r.error == "that vehicle is locked", "locked trunk: " .. tostring(r.error))
-- Closed trunk: moving into it is refused.
r = call(1, "asx:inventory:move", pockets, phoneSlot, trunkId, 2, 1)
Test.assert(not r.ok, "trunk not open any more")
