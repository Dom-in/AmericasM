-- asx-ems edge cases: wrong arg types, unloaded player, disconnect while medic on duty / mid-treatment,
-- rate limits, and hospital check-in money conservation.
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

Test.advanceTicks(5, 50)
if core("IsPlayerLoaded", 1) ~= true then
    Test.connectPlayer(1, "Medic", "cta:00000000000000a1")
    local _, c1 = core("CreateCharacter", 1, { firstname = "Ana", lastname = "Cole", dob = "1987-06-01", sex = "f", height = 166, slot = 1 })
    core("LoadCharacter", 1, c1)
end
if core("IsPlayerLoaded", 2) ~= true then
    Test.connectPlayer(2, "Patient", "cta:00000000000000a2")
    local _, c2 = core("CreateCharacter", 2, { firstname = "Ben", lastname = "Ortiz", dob = "1995-02-20", sex = "m", height = 178, slot = 1 })
    core("LoadCharacter", 2, c2)
end
Test.connectPlayer(81, "EmsUnloaded", "cta:0000000000000m81")
Test.advanceTicks(1, 50)

local cid1 = core("GetPlayerData", 1).citizenid
local cid2 = core("GetPlayerData", 2).citizenid

-- 1. Unloaded player (81) refused on treat and checkin, and does not count as medic on duty.
Test.assert(call(81, "asx:ems:treat").ok == false, "unloaded treat refused")
Test.assert(call(81, "asx:ems:checkin").ok == false, "unloaded checkin refused")

-- 2. Wrong/unexpected extra arguments passed to callbacks do not crash or create money/bills.
pause(2.2)
local bank1 = core("GetMoney", 1, "bank")
local soc0 = core("GetSocietyMoney", "ambulance") or 0
Test.assert(call(1, "asx:ems:treat", "unexpected", 1.5, nil, {}).ok == false, "extra bad args to treat handled cleanly")
Test.assert(call(1, "asx:ems:checkin", "unexpected", -500, 0 / 0).ok == false, "extra bad args to checkin handled cleanly")
Test.assertEq(core("GetMoney", 1, "bank"), bank1, "bank conserved after failed ems calls")
Test.assertEq(core("GetSocietyMoney", "ambulance") or 0, soc0, "EMS society conserved after failed calls")

-- 3. Disconnect mid-action: medic on duty disconnects -> MedicsOnDuty drops to 0, post-drop treat refused;
-- downed patient disconnects -> medic sees nobody close enough and creates zero bills.
core("SetJob", 1, "ambulance", 1)
core("SetDuty", 1, true)
Test.advanceTicks(2, 50)
Test.assertEq(Test.callServerExport("asx-ems", "MedicsOnDuty"), 1, "1 medic on duty")
Test.callServerExport("asx-core", "AsxEngineEmit", "playerDropped", 1, "disconnected")
Test.advanceTicks(2, 50)
Test.assertEq(Test.callServerExport("asx-ems", "MedicsOnDuty"), 0, "0 medics on duty after medic disconnect")
pause(0.6)
Test.assert(call(1, "asx:ems:treat").ok == false, "disconnected medic cannot treat")

Test.assert(core("LoadCharacter", 1, cid1) == true, "medic reloaded")
Test.advanceTicks(2, 50)
Test.assertEq(Test.callServerExport("asx-ems", "MedicsOnDuty"), 1, "medic duty restored on reload")

-- Patient disconnects mid-emergency: treating finds nobody and creates no bill.
local billsBefore = #(Test.callServerExport("asx-billing", "GetBills", cid2).toPay or {})
Test.callServerExport("asx-core", "AsxEngineEmit", "playerDropped", 2, "disconnected")
Test.advanceTicks(2, 50)
pause(0.6)
local noPat = call(1, "asx:ems:treat")
Test.assert(not noPat.ok and noPat.error == "nobody close enough", "dropped patient not treated: " .. tostring(noPat.error))
Test.assertEq(#(Test.callServerExport("asx-billing", "GetBills", cid2).toPay or {}), billsBefore, "no bill created for dropped patient")
Test.assert(core("LoadCharacter", 2, cid2) == true, "patient reloaded")
Test.advanceTicks(1, 50)

-- 4. Rate limit on asx:ems (4 per 2s) and recovery.
pause(2.2)
local hitThrottle = false
for _ = 1, 8 do
    local r = call(2, "asx:ems:treat")
    if not r.ok and r.error == "slow down" then
        hitThrottle = true
        break
    end
end
Test.assert(hitThrottle == true, "ems throttle triggered")
pause(2.2)
local rAfter = call(2, "asx:ems:treat")
Test.assert(not rAfter.ok and rAfter.error == "only medics on duty can treat people", "ems recovers after throttle drain")
