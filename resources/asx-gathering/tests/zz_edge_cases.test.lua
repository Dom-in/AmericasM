-- asx-gathering edge cases: wrong arg types, unloaded player, disconnect mid-gather,
-- rate limits, and tool/haul/money conservation invariants.
local spare = 85
local function moveTo(x, y, z)
    Test.setLocalPlayerPos(x, y, z)
    spare = spare + 1
    Test.connectPlayer(spare, "GathSpare" .. spare, ("cta:0000000000000a%02x"):format(spare))
    Test.advanceTicks(2, 50)
end
local function pause(seconds)
    local t = os.clock()
    while os.clock() - t < seconds do end
end
local function call(src, name, ...)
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
local function inv(name, ...)
    local r = Test.callServerExport("asx-inventory", name, ...)
    if type(r) == "table" and type(r.ok) == "boolean" then
        return r.ok, r.ok and r.value or r.error
    end
    return r
end

Test.advanceTicks(5, 50)
if core("IsPlayerLoaded", 1) ~= true then
    Test.connectPlayer(1, "Angler", "cta:00000000000000a7")
    local _, c1 = core("CreateCharacter", 1, { firstname = "Ola", lastname = "Fisk", dob = "1990-01-01", sex = "x", height = 175, slot = 1 })
    core("LoadCharacter", 1, c1)
end
Test.connectPlayer(81, "GathUnloaded", "cta:0000000000000a81")
Test.advanceTicks(1, 50)

local cid1 = core("GetPlayerData", 1).citizenid
local p1 = inv("PlayerInventoryId", 1)
local spot = { x = -5311.0, y = 3400.0, z = 65.2 } -- fishing spot
if inv("GetItemCount", p1, "fishing_rod") < 1 then
    Test.assert(inv("AddItem", p1, "fishing_rod", 1) == true, "give fishing rod")
end
moveTo(spot.x, spot.y, spot.z)

-- 1. Unloaded player (81) refused everywhere.
Test.assert(call(81, "asx:gathering:start", "fishing").ok == false, "unloaded start refused")
Test.assert(call(81, "asx:gathering:finish").ok == false, "unloaded finish refused")
Test.assert(call(81, "asx:gathering:sell", "fishing").ok == false, "unloaded sell refused")

-- 2. Wrong argument types for activity kind.
pause(2.2)
local badKinds = table.pack(nil, 123, 1.5, -1, {}, "", "woodcutting")
for i = 1, badKinds.n do
    if i % 4 == 0 then pause(2.1) end
    Test.assert(call(1, "asx:gathering:start", badKinds[i]).ok == false, "start rejects kind=" .. tostring(badKinds[i]))
    Test.assert(call(1, "asx:gathering:sell", badKinds[i]).ok == false, "sell rejects kind=" .. tostring(badKinds[i]))
end

-- 3. Disconnect mid-gathering cancels active try and preserves rod + money.
pause(2.1)
local bank0 = core("GetMoney", 1, "bank")
local rods0 = inv("GetItemCount", p1, "fishing_rod")
local st = call(1, "asx:gathering:start", "fishing")
Test.assert(st.ok == true, "started fishing before drop: " .. tostring(st.error))
Test.callServerExport("asx-core", "AsxEngineEmit", "playerDropped", 1, "disconnected")
Test.advanceTicks(2, 50)
local finAfterDrop = call(1, "asx:gathering:finish")
Test.assert(not finAfterDrop.ok and finAfterDrop.error == "start first", "working state cleared on drop: " .. tostring(finAfterDrop.error))
Test.assert(core("LoadCharacter", 1, cid1) == true, "angler reloaded")
Test.advanceTicks(1, 50)
Test.assertEq(inv("GetItemCount", p1, "fishing_rod"), rods0, "rod conserved across drop")
Test.assertEq(core("GetMoney", 1, "bank"), bank0, "bank conserved across drop")

-- 4. Conservation on sell: selling away from spot fails without losing fish or paying money;
-- selling at spot pays exact total and removes exact items.
Test.assert(inv("AddItem", p1, "fish", 3) == true, "add 3 fish")
local fishBefore = inv("GetItemCount", p1, "fish")
moveTo(0.0, 0.0, 0.0) -- away from buyer
pause(2.1)
local failSell = call(1, "asx:gathering:sell", "fishing")
Test.assert(not failSell.ok and failSell.error == "the buyer is at the spot", "cannot sell away from buyer")
Test.assertEq(inv("GetItemCount", p1, "fish"), fishBefore, "fish not lost on failed sell")
Test.assertEq(core("GetMoney", 1, "bank"), bank0, "bank unchanged on failed sell")

moveTo(spot.x, spot.y, spot.z)
pause(0.5)
local okSell = call(1, "asx:gathering:sell", "fishing")
Test.assert(okSell.ok == true and okSell.earned == fishBefore * 35, "sold at spot for exact price")
Test.assertEq(inv("GetItemCount", p1, "fish"), 0, "all fish removed on sale")
Test.assertEq(core("GetMoney", 1, "bank"), bank0 + fishBefore * 35, "exact proceeds deposited")
Test.assertEq(inv("GetItemCount", p1, "fishing_rod"), rods0, "tool never sold")

-- 5. Rate limit on asx:gathering (6 per 2s) and recovery.
pause(2.1)
local hitThrottle = false
for _ = 1, 10 do
    local r = call(1, "asx:gathering:finish")
    if not r.ok and r.error == "slow down" then
        hitThrottle = true
        break
    end
end
Test.assert(hitThrottle == true, "gathering throttle triggered")
pause(2.1)
Test.assert(call(1, "asx:gathering:start", "fishing").ok == true, "gathering recovers after throttle drain")
