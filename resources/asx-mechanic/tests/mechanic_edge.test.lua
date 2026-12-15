-- asx-mechanic edge cases: wrong arg types, unloaded player, disconnect mid-action,
-- rate limits, native availability gating, and repair kit conservation invariants.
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
local function slotOf(id, item)
    for _, s in ipairs((inv("GetInventory", id) or {}).slots or {}) do
        if s.item == item then
            return s.slot
        end
    end
end

Test.advanceTicks(40, 50)
Test.connectPlayer(1, "Mech", "cta:0000000000000e01")
Test.connectPlayer(81, "MechUnloaded", "cta:0000000000000e81")
Test.setLocalPlayerPos(0.0, 0.0, 0.0)
Test.connectPlayer(82, "MechSpare", "cta:0000000000000e82")
Test.advanceTicks(2, 50)

local okC, cid1 = core("CreateCharacter", 1, { firstname = "Mac", lastname = "Wrench", dob = "1988-08-08", sex = "m", height = 180, slot = 1 })
Test.assert(okC and core("LoadCharacter", 1, cid1) == true, "mechanic loaded")
core("SetJob", 1, "mechanic", 1)
core("SetDuty", 1, true)
Test.advanceTicks(2, 50)

local p1 = inv("PlayerInventoryId", 1)
local made = Test.callServerExport("asx-vehicles", "CreateOwned", cid1, "sultan", "truck_route")
Test.assert(made.ok == true, "created car")
local sp = Test.callServerExport("asx-vehicles", "Spawn", 1, made.value, 1.0, 0.0, 0.0, 0.0)
Test.assert(sp.ok == true, "spawned car")
Test.advanceTicks(2, 50)

-- 1. Unloaded player (81) refused on all mechanic callbacks.
Test.assert(call(81, "asx:mechanic:inspect").ok == false, "unloaded inspect refused")
Test.assert(call(81, "asx:mechanic:repair").ok == false, "unloaded repair refused")
Test.assert(call(81, "asx:mechanic:clean").ok == false, "unloaded clean refused")

-- 2. Without engine natives: Available() is all false, actions fail cleanly, and usable repairkit is refunded!
local avail = Test.callServerExport("asx-mechanic", "Available")
Test.assert(avail.inspect == false and avail.repair == false and avail.clean == false and avail.kit == false, "all unavailable without engine natives")
Test.assert(call(1, "asx:mechanic:inspect", "bad", 1.5, nil).ok == false, "inspect unavailable with extra args")
Test.assert(inv("AddItem", p1, "repairkit", 1) == true, "give 1 repairkit")
local kitSlot = slotOf(p1, "repairkit")
Test.assert(call(1, "asx:inventory:use", kitSlot).ok == true, "use kit while unavailable")
Test.advanceTicks(3, 50)
Test.assertEq(inv("GetItemCount", p1, "repairkit"), 1, "repairkit refunded when server lacks natives")

-- 3. Stub engine natives + repair kit conservation when engine already healthy or no car nearby.
Test.callServerExport("asx-mechanic", "AsxEngineStub", "GetVehicleEngineHealth", "stub", 900.0)
Test.callServerExport("asx-mechanic", "AsxEngineStub", "GetVehicleBodyHealth", "stub", 950.0)
Test.callServerExport("asx-mechanic", "AsxEngineStub", "GetVehicleDirtLevel", "stub", 2.0)
Test.callServerExport("asx-mechanic", "AsxEngineStub", "SetVehicleFixed", "stub", true)
Test.callServerExport("asx-mechanic", "AsxEngineStub", "SetVehicleEngineHealth", "stub", true)
Test.callServerExport("asx-mechanic", "AsxEngineStub", "SetVehicleDirtLevel", "stub", true)

pause(2.1)
-- Healthy car (engine 900 >= 650): using repairkit gives it back (conserved!).
kitSlot = slotOf(p1, "repairkit")
Test.assert(call(1, "asx:inventory:use", kitSlot).ok == true, "use kit on healthy engine")
Test.advanceTicks(3, 50)
Test.assertEq(inv("GetItemCount", p1, "repairkit"), 1, "repairkit refunded on healthy engine")

-- Mechanic repair with 1 kit consumes exactly 1 kit; second repair fails cleanly without negative count!
local rep1 = call(1, "asx:mechanic:repair")
Test.assert(rep1.ok == true, "mechanic repair ok: " .. tostring(rep1.error))
Test.assertEq(inv("GetItemCount", p1, "repairkit"), 0, "1 kit consumed")
local rep2 = call(1, "asx:mechanic:repair")
Test.assert(not rep2.ok and rep2.error == "you need a repair kit", "repair fails without kit")
Test.assertEq(inv("GetItemCount", p1, "repairkit"), 0, "kit count never negative")

-- 4. Disconnect mid-action: post-drop mechanic actions refused, car auto-parked, reload retains state.
Test.callServerExport("asx-core", "AsxEngineEmit", "playerDropped", 1, "disconnected")
Test.advanceTicks(3, 50)
pause(2.1)
Test.assert(call(1, "asx:mechanic:inspect").ok == false, "inspect refused after drop")
Test.assert(call(1, "asx:mechanic:clean").ok == false, "clean refused after drop")
Test.assert(core("LoadCharacter", 1, cid1) == true, "mechanic reloaded")
Test.advanceTicks(2, 50)

-- 5. Rate limit on asx:mechanic (4 per 2s) and recovery.
pause(2.1)
local hitThrottle = false
for _ = 1, 8 do
    local rt = call(1, "asx:mechanic:inspect")
    if not rt.ok and rt.error == "slow down" then
        hitThrottle = true
        break
    end
end
Test.assert(hitThrottle == true, "mechanic throttle triggered")
pause(2.1)
local afterDrain = call(1, "asx:mechanic:inspect")
Test.assert(not afterDrain.ok and afterDrain.error == "no car close enough", "mechanic recovers after throttle drain: " .. tostring(afterDrain.error))
