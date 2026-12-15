-- asx-garages edge cases: wrong arg types, unloaded player, disconnect mid-action,
-- rate limits, and impound fee + vehicle state conservation.
local spare = 85
local function moveTo(x, y, z)
    Test.setLocalPlayerPos(x, y, z)
    spare = spare + 1
    Test.connectPlayer(spare, "GarSpare" .. spare, ("cta:0000000000000g%02x"):format(spare))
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
    if type(res) == "table" and res.__asxParts ~= nil then
        Test.advanceTicks(2, 50)
        res = Test.callServerExport("asx-garages", "AsxWirePeek", res.__asxParts)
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
local function veh(name, ...)
    local r = Test.callServerExport("asx-vehicles", name, ...)
    if type(r) == "table" and type(r.ok) == "boolean" then
        return r.ok, r.ok and r.value or r.error
    end
    return r
end

Test.advanceTicks(5, 50)
if core("IsPlayerLoaded", 1) ~= true then
    Test.connectPlayer(1, "GarUser", "cta:0000000000000g01")
    local _, c1 = core("CreateCharacter", 1, { firstname = "Gar", lastname = "User", dob = "1990-01-01", sex = "m", height = 180, slot = 1 })
    core("LoadCharacter", 1, c1)
end
Test.connectPlayer(81, "GarUnloaded", "cta:0000000000000g81")
Test.advanceTicks(1, 50)

local cid1 = core("GetPlayerData", 1).citizenid
local okCar, plate = veh("CreateOwned", cid1, "sultan", "truck_route")
Test.assert(okCar == true and type(plate) == "string", "created test vehicle: " .. tostring(plate))

-- 1. Unloaded player (81) refused on every callback.
Test.assert(call(81, "asx:garages:open", "truck_route").ok == false, "unloaded open refused")
Test.assert(call(81, "asx:garages:takeout", "truck_route", plate).ok == false, "unloaded takeout refused")
Test.assert(call(81, "asx:garages:park", "truck_route").ok == false, "unloaded park refused")
Test.assert(call(81, "asx:garages:release", plate, "bank").ok == false, "unloaded release refused")
Test.assert(call(81, "asx:garages:impound").ok == false, "unloaded impound refused")

-- 2. Wrong argument types at garage.
moveTo(-5311.0, 3414.9, 65.4) -- truck_route
pause(2.5)
local badIds = table.pack(nil, 123, {}, "no_such_garage")
for i = 1, badIds.n do
    pause(0.45)
    Test.assert(call(1, "asx:garages:open", badIds[i]).ok == false, "open rejects id=" .. tostring(badIds[i]))
end
local badPlates = table.pack(nil, 123, {}, "NOPLATE1")
for i = 1, badPlates.n do
    pause(0.45)
    Test.assert(call(1, "asx:garages:takeout", "truck_route", badPlates[i]).ok == false, "takeout rejects plate=" .. tostring(badPlates[i]))
end
pause(0.45)
Test.assert(call(1, "asx:garages:takeout", "impound", plate).ok == false, "cannot takeout from impound")
pause(0.45)
Test.assert(call(1, "asx:garages:park", "impound").ok == false, "cannot park at impound")

-- 3. Takeout + disconnect mid-action: car auto-parks, post-drop callbacks refused, reload retains car.
pause(0.45)
local out = call(1, "asx:garages:takeout", "truck_route", plate)
Test.assert(out.ok == true, "takeout ok: " .. tostring(out.error))
Test.assert(veh("GetSpawned", plate) ~= nil, "car spawned")
Test.callServerExport("asx-core", "AsxEngineEmit", "playerDropped", 1, "disconnected")
Test.advanceTicks(3, 50)
Test.assertEq(veh("GetSpawned", plate), nil, "car auto-stored on disconnect")
pause(0.45)
Test.assert(call(1, "asx:garages:open", "truck_route").ok == false, "open refused after drop")
Test.assert(core("LoadCharacter", 1, cid1) == true, "reloaded player 1")
Test.advanceTicks(1, 50)

-- 4. Impound release conservation: insufficient funds must keep car impounded and money unchanged;
-- valid release charges exact impoundFee ($500) and moves car to stored.
Test.assert(veh("Despawn", plate, "impound", "", 500) == true, "put car in impound with $500 fee")
moveTo(-5281.5, 3433.3, 65.8) -- impound
local origBank = core("GetMoney", 1, "bank")
core("SetMoney", 1, "bank", 100, "broke test")
Test.advanceTicks(1, 50)
pause(0.45)
local failRel = call(1, "asx:garages:release", plate, "bank")
Test.assert(not failRel.ok, "release fails when player cannot afford fee")
Test.assertEq(core("GetMoney", 1, "bank"), 100, "bank unchanged on failed release")
-- Restore funds and release cleanly.
core("SetMoney", 1, "bank", math.max(origBank, 1000), "restore")
Test.advanceTicks(1, 50)
local bankBeforeRel = core("GetMoney", 1, "bank")
pause(0.45)
local okRel = call(1, "asx:garages:release", plate, "bank")
Test.assert(okRel.ok == true, "impound released: " .. tostring(okRel.error))
Test.assertEq(core("GetMoney", 1, "bank"), bankBeforeRel - 500, "exact $500 impound fee charged")
-- Releasing same plate a second time must fail and NOT charge again!
pause(0.45)
Test.assert(call(1, "asx:garages:release", plate, "bank").ok == false, "cannot release twice")
Test.assertEq(core("GetMoney", 1, "bank"), bankBeforeRel - 500, "no double charge on second release")

-- 5. Rate limit on asx:garages (8 per 3s) and recovery.
pause(2.5)
local hitThrottle = false
for _ = 1, 14 do
    local rt = call(1, "asx:garages:open", "impound")
    if not rt.ok and rt.error == "slow down" then
        hitThrottle = true
        break
    end
end
Test.assert(hitThrottle == true, "garages throttle triggered")
pause(1.0)
Test.assert(call(1, "asx:garages:open", "impound").ok == true, "garages recovers after throttle drain")
