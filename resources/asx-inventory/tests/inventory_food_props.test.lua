-- Food keeps for its shelf life and is thrown away once it has gone off; stacks of the same food
-- keep the soonest expiry. Props are set down from the pockets and only their owner picks them up.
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
local function cid(src)
    return inv("PlayerInventoryId", src):match("^player:(.+)$")
end

Test.setLocalPlayerPos(0.0, 0.0, 0.0)
Test.connectPlayer(8, "Spare", "cta:00000000000000e8") -- refreshes the server's copy of positions
Test.advanceTicks(2, 50)
local pIvy = inv("PlayerInventoryId", 1)
for _, item in ipairs({ "burger", "donut", "soda", "camp_chair" }) do
    local n = inv("GetItemCount", pIvy, item)
    if n > 0 then
        inv("RemoveItem", pIvy, item, n)
    end
end

-- New food gets an expiry; more of it joins the stack and keeps the soonest one.
local ok, err = inv("AddItem", pIvy, "burger", 2)
Test.assert(ok == true, "burgers given: " .. tostring(err))
local snap = inv("GetInventory", pIvy)
Test.assert(type(snap.now) == "number" and snap.now > 0, "snapshot carries the server clock")
local slot, s = slotOf(snap, "burger")
Test.assert(s and type(s.metadata) == "table" and type(s.metadata.expires) == "number", "burger has an expiry")
local life = s.metadata.expires - snap.now
Test.assert(life > 14000 and life <= 14400, "burger keeps four hours, got " .. tostring(life))
Test.assert(not s.spoiled, "fresh burger is not spoiled")
Test.assert(inv("AddItem", pIvy, "burger", 1, { expires = s.metadata.expires + 600 }) == true, "a later burger")
snap = inv("GetInventory", pIvy)
local burgers = 0
for _, x in ipairs(snap.slots) do
    if x.item == "burger" then
        burgers = burgers + 1
    end
end
Test.assertEq(burgers, 1, "burgers share one slot")
local _, s2 = slotOf(snap, "burger")
Test.assertEq(s2.count, 3, "three burgers")
Test.assertEq(s2.metadata.expires, s.metadata.expires, "the stack keeps the soonest expiry")

-- Splitting off one and putting it back joins again.
local free
for n = 6, snap.maxSlots do
    local taken = false
    for _, x in ipairs(snap.slots) do
        taken = taken or x.slot == n
    end
    if not taken then
        free = n
        break
    end
end
local r = call(1, "asx:inventory:move", pIvy, slot, pIvy, free, 1)
Test.assert(r.ok == true, "split one burger: " .. tostring(r.error))
r = call(1, "asx:inventory:move", pIvy, free, pIvy, slot, 1)
Test.assert(r.ok == true, "put it back: " .. tostring(r.error))
Test.assertEq(slotOf(inv("GetInventory", pIvy), "burger"), slot, "back in its stack")
Test.assertEq(select(2, slotOf(inv("GetInventory", pIvy), "burger")).count, 3, "still three")

-- Eating a fresh burger uses one up.
local t0 = os.clock()
while os.clock() - t0 < 1.2 do end
r = call(1, "asx:inventory:use", slot)
Test.assert(r.ok == true and r.value == nil, "ate a burger: " .. tostring(r.error))
Test.assertEq(inv("GetItemCount", pIvy, "burger"), 2, "one eaten")

-- Food that has gone off shows so and is thrown away, not eaten.
Test.assert(inv("AddItem", pIvy, "donut", 2, { expires = 1 }) == true, "old donuts")
snap = inv("GetInventory", pIvy)
local dSlot, d = slotOf(snap, "donut")
Test.assert(d.spoiled == true, "old donuts are marked gone off")
r = call(1, "asx:inventory:use", dSlot)
Test.assert(r.ok == true and r.value == "spoiled", "old donut thrown away: " .. tostring(r.value or r.error))
Test.assertEq(inv("GetItemCount", pIvy, "donut"), 1, "one thrown away")
-- Water does not go off.
Test.assert(inv("AddItem", pIvy, "water", 1) == true, "water given")
local _, w = slotOf(inv("GetInventory", pIvy), "water")
Test.assert(w.metadata == nil or w.metadata.expires == nil, "water has no expiry")
inv("RemoveItem", pIvy, "water", inv("GetItemCount", pIvy, "water"))

-- Eating refills hunger, drinking refills thirst, both capped at 100.
core("SetMetadata", 1, "hunger", 50)
core("SetMetadata", 1, "thirst", 90)
Test.assert(inv("AddItem", pIvy, "burger", 1) == true, "burger given")
Test.assert(inv("AddItem", pIvy, "soda", 1) == true, "soda given")
t0 = os.clock()
while os.clock() - t0 < 1.2 do end
r = call(1, "asx:inventory:use", (slotOf(inv("GetInventory", pIvy), "burger")))
Test.assert(r.ok == true, "burger eaten: " .. tostring(r.error))
Test.assertEq(core("GetMetadata", 1, "hunger"), 90, "burger refills 40 hunger")
t0 = os.clock()
while os.clock() - t0 < 1.2 do end
r = call(1, "asx:inventory:use", (slotOf(inv("GetInventory", pIvy), "soda")))
Test.assert(r.ok == true, "soda drunk: " .. tostring(r.error))
Test.assertEq(core("GetMetadata", 1, "thirst"), 100, "thirst capped at 100")

-- A prop is set down in front of its owner and only the owner picks it up.
local before = #inv("GetPlaced", cid(1))
Test.assert(inv("AddItem", pIvy, "camp_chair", 1) == true, "chair given")
local cSlot, chair = slotOf(inv("GetInventory", pIvy), "camp_chair")
Test.assert(chair.usable == true, "a prop is usable")
t0 = os.clock()
while os.clock() - t0 < 1.2 do end
r = call(1, "asx:inventory:use", cSlot)
Test.assert(r.ok == true, "chair set down: " .. tostring(r.error))
Test.assertEq(inv("GetItemCount", pIvy, "camp_chair"), 0, "chair left the pockets")
local placed = inv("GetPlaced", cid(1))
Test.assertEq(#placed, before + 1, "one prop set down")
local p = placed[#placed]
Test.assertEq(p.item, "camp_chair", "it is the chair")
local dist = math.sqrt(p.x ^ 2 + p.y ^ 2)
Test.assert(math.abs(dist - 1.2) < 0.01, "set down 1.2 m away, got " .. tostring(dist))

r = call(2, "asx:inventory:pickup")
Test.assert(r.ok == false, "someone else cannot pick it up")
Test.setLocalPlayerPos(30.0, 0.0, 0.0)
Test.connectPlayer(9, "Spare2", "cta:00000000000000e9")
Test.advanceTicks(2, 50)
r = call(1, "asx:inventory:pickup")
Test.assert(r.ok == false, "too far away to pick it up")
Test.setLocalPlayerPos(0.0, 0.0, 0.0)
Test.connectPlayer(10, "Spare3", "cta:00000000000000ea")
Test.advanceTicks(2, 50)
t0 = os.clock()
while os.clock() - t0 < 1.2 do end
r = call(1, "asx:inventory:pickup")
Test.assert(r.ok == true and r.value == "Camping Chair", "picked up: " .. tostring(r.value or r.error))
Test.assertEq(inv("GetItemCount", pIvy, "camp_chair"), 1, "chair back in the pockets")
Test.assertEq(#inv("GetPlaced", cid(1)), before, "nothing left standing")
r = call(1, "asx:inventory:pickup")
Test.assert(r.ok == false, "nothing more to pick up")
