-- Fishing: tool and spot needed, the server keeps the clock, walking off spoils the try,
-- the catch is sold at the spot.
local function pause(seconds)
    local t = os.clock()
    while os.clock() - t < seconds do end
end
local function wall(seconds)
    local t = os.time()
    while os.time() - t < seconds do end
end
local function call(src, name, ...)
    pause(0.3)
    Test.advanceTicks(1, 50)
    local ok, res = Test.awaitCallback(src, name, ...)
    Test.assert(ok, name .. " raised: " .. tostring(res))
    return res
end
local function core(name, ...)
    local r = Test.callServerExport("asx-core", name, ...)
    if type(r) == "table" and type(r.ok) == "boolean" then
        return r.ok, r.ok and r.value or r.error
    end
    return r
end
local spare = 30
local function moveTo(x, y, z)
    Test.setLocalPlayerPos(x, y, z)
    spare = spare + 1
    Test.connectPlayer(spare, "Spare" .. spare, ("cta:00000000000000%02x"):format(spare))
    Test.advanceTicks(2, 50)
end

Test.advanceTicks(30, 50)
Test.connectPlayer(1, "Angler", "cta:00000000000000a7")
local _, cid = core("CreateCharacter", 1, { firstname = "Ola", lastname = "Fisk", dob = "1990-01-01", sex = "x", height = 175, slot = 1 })
core("LoadCharacter", 1, cid)
local pockets = Test.callServerExport("asx-inventory", "PlayerInventoryId", 1)
local spot = { x = -5311.0, y = 3400.0, z = 65.2 }

moveTo(0.0, 0.0, 0.0)
local r = call(1, "asx:gathering:start", "fishing")
Test.assert(not r.ok and r.error == "nothing to do here", "away from the spot: " .. tostring(r.error))
moveTo(spot.x, spot.y, spot.z)
r = call(1, "asx:gathering:start", "fishing")
Test.assert(not r.ok and r.error == "you need a fishing rod", "rod needed: " .. tostring(r.error))
r = call(1, "asx:gathering:start", "mining")
Test.assert(not r.ok and r.error == "nothing to do here", "no quarry at the pier")
Test.assert(Test.callServerExport("asx-inventory", "AddItem", pockets, "fishing_rod", 1).ok, "rod")
r = call(1, "asx:gathering:finish")
Test.assert(not r.ok and r.error == "start first", "finish needs a start")
r = call(1, "asx:gathering:start", "fishing")
Test.assert(r.ok and r.seconds == 8, "fishing: " .. tostring(r.error))
r = call(1, "asx:gathering:finish")
Test.assert(not r.ok and r.error == "too soon", "the server keeps the clock: " .. tostring(r.error))
r = call(1, "asx:gathering:start", "fishing")
wall(9)
r = call(1, "asx:gathering:finish")
Test.assert(r.ok and (r.item == "fish" or r.item == "fish_large" or r.item == "old_boot"), "caught: " .. tostring(r.error))
local caught = r.item

-- Walking off spoils the try.
r = call(1, "asx:gathering:start", "fishing")
moveTo(0.0, 0.0, 0.0)
wall(9)
r = call(1, "asx:gathering:finish")
Test.assert(not r.ok and r.error == "you walked away", "walked away: " .. tostring(r.error))

-- Selling at the spot: fish pay, the boot stays.
moveTo(spot.x, spot.y, spot.z)
Test.callServerExport("asx-inventory", "AddItem", pockets, "fish", 2)
local bank = core("GetMoney", 1, "bank")
r = call(1, "asx:gathering:sell", "fishing")
local fish = 2 + (caught == "fish" and 1 or 0)
local expected = fish * 35 + (caught == "fish_large" and 90 or 0)
Test.assert(r.ok and r.earned == expected, "sold: " .. tostring(r.error) .. " " .. tostring(r.earned))
Test.assertEq(core("GetMoney", 1, "bank"), bank + expected, "paid into the bank")
Test.assertEq(Test.callServerExport("asx-inventory", "GetItemCount", pockets, "fish"), 0, "fish gone")
r = call(1, "asx:gathering:sell", "fishing")
Test.assert(not r.ok and r.error == "nothing to sell", "nothing left to sell")
Test.assertEq(Test.callServerExport("asx-inventory", "GetItemCount", pockets, "fishing_rod"), 1, "rod kept")
