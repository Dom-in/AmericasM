-- Ground drops: the first item put on empty ground makes a drop; anyone standing there shares it;
-- walking away closes it; an emptied drop is removed. Outside a car K opens no glovebox.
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
local function slotOf(snap, item)
    for _, s in ipairs(snap.slots) do
        if s.item == item then
            return s.slot, s
        end
    end
end

-- Runs after inventory.test.lua in the same server: players 1 and 2 are loaded there; this
-- file loads its own pair only when run alone.
-- The rate limit counts CPU seconds: burn a moment so the last file's moves have run out.
local t0 = os.clock()
while os.clock() - t0 < 1.5 do end
Test.advanceTicks(2, 50)
if inv("PlayerInventoryId", 1) == nil then
    Test.connectPlayer(1, "Ivy", "cta:00000000000000d1")
    Test.connectPlayer(2, "Max", "cta:00000000000000d2")
    local _, a = core("CreateCharacter", 1, { firstname = "Ivy", lastname = "Stone", dob = "1992-02-02", sex = "f", height = 170, slot = 1 })
    local _, b = core("CreateCharacter", 2, { firstname = "Max", lastname = "Reed", dob = "1990-03-03", sex = "m", height = 182, slot = 1 })
    core("LoadCharacter", 1, a)
    core("LoadCharacter", 2, b)
end
Test.setLocalPlayerPos(0.0, 0.0, 0.0)
Test.advanceTicks(2, 50)
local pIvy, pMax = inv("PlayerInventoryId", 1), inv("PlayerInventoryId", 2)
local maxBread = inv("GetItemCount", pMax, "bread")
local ivyBread = inv("GetItemCount", pIvy, "bread")
Test.assert(inv("AddItem", pIvy, "bread", 5) == true, "bread given")

-- Nothing on the ground yet: the other side is empty ground.
local g = call(1, "asx:inventory:get")
Test.assertEq(g.other.id, "ground", "empty ground shown")
Test.assertEq(g.other.kind, "drop", "ground uses the drop look")

-- Can't take from empty ground or write to a made-up drop.
local r = call(1, "asx:inventory:move", "ground", 1, pIvy, 10, 1)
Test.assert(not r.ok, "nothing to take from empty ground")
r = call(1, "asx:inventory:move", pIvy, 1, "drop:1-1", 1, 1)
Test.assert(not r.ok, "unknown drop refused")

-- Putting bread down makes a drop.
local from = slotOf(g.player, "bread")
r = call(1, "asx:inventory:move", pIvy, from, "ground", 1, 3)
Test.assert(r.ok, "dropped: " .. tostring(r.error))
Test.assertEq(inv("GetItemCount", pIvy, "bread"), ivyBread + 2, "two left in pockets")
g = call(1, "asx:inventory:get")
local drop = g.other.id
Test.assert(drop:find("^drop:") ~= nil and g.other.slots[1] or g.other.slots["1"], "drop holds the bread: " .. tostring(drop))

-- Max stands at the same spot: he sees the same drop and picks the bread up.
local m = call(2, "asx:inventory:get")
Test.assertEq(m.other.id, drop, "max sees the drop")
r = call(2, "asx:inventory:move", drop, 1, pMax, 1, 2)
Test.assert(r.ok, "max took two: " .. tostring(r.error))
Test.assertEq(inv("GetItemCount", pMax, "bread"), maxBread + 2, "max has two")

-- Ivy walks away: the drop is out of reach for her and she gets empty ground there.
Test.setLocalPlayerPos(50.0, 0.0, 0.0)
Test.connectPlayer(9, "Spare", "cta:00000000000000d9") -- refreshes the server's copy of positions
Test.advanceTicks(2, 50)
r = call(1, "asx:inventory:move", drop, 1, pIvy, 9, 1)
Test.assert(not r.ok, "too far from the drop")
g = call(1, "asx:inventory:get")
Test.assertEq(g.other.id, "ground", "away from the drop: empty ground")

-- Max takes the last one; the empty drop is removed within a few seconds.
r = call(2, "asx:inventory:move", drop, 1, pMax, 1, 1)
Test.assert(r.ok, "max took the last: " .. tostring(r.error))
Test.advanceTicks(130, 50)
m = call(2, "asx:inventory:get")
Test.assertEq(m.other.id, "ground", "emptied drop removed")
Test.assertEq(inv("GetItemCount", pMax, "bread"), maxBread + 3, "max kept all three")

-- Outside a car, K looks for a trunk, never a glovebox.
r = call(1, "asx:inventory:trunk")
Test.assert(not r.ok and r.error ~= nil, "no car: " .. tostring(r.error))

-- Weapons: each pistol gets its own serial; the player holds the gun only while it is in their
-- pockets, and putting it on the ground takes it away.
local PISTOL = 703302368
Test.setLocalPlayerPos(0.0, 0.0, 0.0)
Test.advanceTicks(2, 50)
Test.assert(inv("AddItem", pIvy, "weapon_pistol", 2) == true, "two pistols given")
local snap = Test.callServerExport("asx-inventory", "GetInventory", pIvy)
local serials, gun = {}, nil
for _, s in ipairs(snap.slots) do
    if s.item == "weapon_pistol" then
        Test.assert(type(s.metadata) == "table" and type(s.metadata.serial) == "string" and #s.metadata.serial == 9, "serial set")
        serials[#serials + 1] = s.metadata.serial
    end
end
Test.assertEq(#serials, 2, "two pistol slots")
Test.assert(serials[1] ~= serials[2], "serials differ")
local armedNow = Test.callServerExport("asx-inventory", "ArmedWeapons", 1)
Test.assertEq(#armedNow, 1, "holds one weapon kind")
Test.assertEq(armedNow[1], PISTOL, "holds the pistol")
local t1 = os.clock()
while os.clock() - t1 < 1.5 do end
for i = 1, 2 do
    local g2 = call(1, "asx:inventory:get") -- empty ground first, then the drop the first gun made
    gun = slotOf(g2.player, "weapon_pistol")
    local r2 = call(1, "asx:inventory:move", pIvy, gun, g2.other.id, i, 1)
    Test.assert(r2.ok, "pistol put down: " .. tostring(r2.error))
end
Test.assertEq(inv("GetItemCount", pIvy, "weapon_pistol"), 0, "no pistol left")
Test.assertEq(#Test.callServerExport("asx-inventory", "ArmedWeapons", 1), 0, "gun taken away")
