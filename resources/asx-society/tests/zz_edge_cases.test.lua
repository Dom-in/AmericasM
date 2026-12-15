-- asx-society edge cases: wrong arg types, unloaded player, disconnect mid-action,
-- rate limits, and company/payday money conservation invariants.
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
        res = Test.callServerExport("asx-society", "AsxWirePeek", res.__asxParts)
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

Test.advanceTicks(5, 50)
Test.connectPlayer(80, "SocBoss", "cta:0000000000000c80")
Test.connectPlayer(81, "SocUnloaded", "cta:0000000000000c81")
Test.connectPlayer(82, "SocStaff", "cta:0000000000000c82")
Test.advanceTicks(1, 50)

local okA, cidBoss = core("CreateCharacter", 80, { firstname = "Sora", lastname = "Boss", dob = "1984-01-01", sex = "f", height = 168, slot = 1 })
Test.advanceTicks(1, 50)
local okB, cidStaff = core("CreateCharacter", 82, { firstname = "Sora", lastname = "Worker", dob = "1992-01-01", sex = "m", height = 178, slot = 1 })
Test.advanceTicks(1, 50)
Test.assert(okA and core("LoadCharacter", 80, cidBoss) == true, "boss loaded: " .. tostring(cidBoss))
Test.advanceTicks(1, 50)
Test.assert(okB and core("LoadCharacter", 82, cidStaff) == true, "staff loaded: " .. tostring(cidStaff))
Test.assert(core("SetJob", 80, "mechanic", 2) == true, "boss set to mechanic grade 2") -- boss of mechanic
Test.advanceTicks(1, 50)

-- 1. Unloaded player (81) refused on every callback.
Test.assert(call(81, "asx:society:open").ok == false, "unloaded open refused")
Test.assert(call(81, "asx:society:hire", 82, 0).ok == false, "unloaded hire refused")
Test.assert(call(81, "asx:society:rank", cidStaff, 1).ok == false, "unloaded rank refused")
Test.assert(call(81, "asx:society:fire", cidStaff).ok == false, "unloaded fire refused")
Test.assert(call(81, "asx:society:wage", 0, 100).ok == false, "unloaded wage refused")
Test.assert(call(81, "asx:society:storage").ok == false, "unloaded storage refused")
Test.assert(call(81, "asx:society:stash", "police").ok == false, "unloaded stash refused")

-- 2. Wrong argument types on exports and callbacks.
Test.assertEq(Test.callServerExport("asx-society", "GetWage", nil, 0), 0, "GetWage nil job")
Test.assertEq(Test.callServerExport("asx-society", "GetWage", 123, 0), 0, "GetWage numeric job")
Test.assertEq(Test.callServerExport("asx-society", "GetWage", "nosuch", 0), 0, "GetWage unknown job")

pause(1.5)
local badGrades = table.pack(nil, "abc", 1.5, -1, 2, 99, 0 / 0, {})
for i = 1, badGrades.n do
    pause(0.45)
    Test.assert(call(80, "asx:society:hire", 82, badGrades[i]).ok == false, "hire rejects grade=" .. tostring(badGrades[i]))
end
local badWages = table.pack(nil, "abc", 1.5, -50, 0 / 0, 1 / 0, 9999999, {})
for i = 1, badWages.n do
    pause(0.45)
    Test.assert(call(80, "asx:society:wage", 0, badWages[i]).ok == false, "wage rejects amount=" .. tostring(badWages[i]))
end
pause(0.45)
Test.assert(call(80, "asx:society:wage", "abc", 100).ok == false, "wage rejects string grade")
pause(0.45)
Test.assert(call(80, "asx:society:wage", 1.5, 100).ok == false, "wage rejects float grade")
pause(0.45)
Test.assert(call(80, "asx:society:rank", nil, 1).ok == false, "rank rejects nil cid")
pause(0.45)
Test.assert(call(80, "asx:society:rank", cidBoss, 1).ok == false, "boss cannot change own rank")
pause(0.45)
Test.assert(call(80, "asx:society:stash", nil).ok == false, "stash rejects nil job")
pause(0.45)
Test.assert(call(80, "asx:society:stash", 123).ok == false, "stash rejects numeric job")

-- 3. Hire + disconnect mid-action (employee disconnects, boss manages offline; boss disconnects, calls refused).
pause(0.45)
Test.assert(call(80, "asx:society:hire", 82, 0).ok == true, "hired staff at grade 0")
Test.callServerExport("asx-core", "AsxEngineEmit", "playerDropped", 82, "disconnected")
Test.advanceTicks(2, 50)
pause(0.45)
Test.assert(call(80, "asx:society:rank", cidStaff, 1).ok == true, "boss can promote offline employee")
Test.assert(core("LoadCharacter", 82, cidStaff) == true, "staff reloaded")
Test.advanceTicks(1, 50)
Test.assertEq(core("GetPlayerData", 82).job.grade, 1, "offline promotion persisted")

Test.callServerExport("asx-core", "AsxEngineEmit", "playerDropped", 80, "disconnected")
Test.advanceTicks(2, 50)
pause(0.45)
Test.assert(call(80, "asx:society:open").ok == false, "dropped boss cannot open menu")
Test.assert(core("LoadCharacter", 80, cidBoss) == true, "boss reloaded")
Test.advanceTicks(1, 50)

-- 4. Payday conservation invariant: broke company never overdraws or creates money; funded company conserves exact wage.
core("SetDuty", 82, true)
pause(0.45)
Test.assert(call(80, "asx:society:wage", 1, 500).ok == true, "set mechanic grade 1 wage to 500")
-- Drain mechanic society account to 0 if anything was in it.
local mechBal = core("GetSocietyMoney", "mechanic") or 0
if mechBal > 0 then
    core("RemoveSocietyMoney", "mechanic", mechBal, "drain")
end
Test.advanceTicks(1, 50)
local staffBank0 = core("GetMoney", 82, "bank")
Test.assert(Test.callServerExport("asx-society", "RunPayday") == true, "run payday while broke")
Test.advanceTicks(15, 50)
Test.assertEq(core("GetSocietyMoney", "mechanic"), 0, "broke company not overdrawn")
Test.assertEq(core("GetMoney", 82, "bank"), staffBank0, "worker not paid from empty company")

-- Now fund company with exactly 500 and run payday: sum of company + worker bank conserved!
core("AddSocietyMoney", "mechanic", 500, "payroll")
Test.advanceTicks(1, 50)
local combinedBefore = core("GetSocietyMoney", "mechanic") + core("GetMoney", 82, "bank")
Test.assert(Test.callServerExport("asx-society", "RunPayday") == true, "run funded payday")
Test.advanceTicks(15, 50)
Test.assertEq(core("GetSocietyMoney", "mechanic"), 0, "company paid exact wage")
Test.assertEq(core("GetMoney", 82, "bank"), staffBank0 + 500, "worker received exact wage")
Test.assertEq(core("GetSocietyMoney", "mechanic") + core("GetMoney", 82, "bank"), combinedBefore, "payday conserved total money")

-- 5. Rate limit on asx:society (8 per 3s) and recovery.
pause(2.5)
local hitThrottle = false
for _ = 1, 14 do
    local rt = call(80, "asx:society:open")
    if not rt.ok and rt.error == "slow down" then
        hitThrottle = true
        break
    end
end
Test.assert(hitThrottle == true, "society throttle triggered")
pause(1.0)
Test.assert(call(80, "asx:society:open").ok == true, "society recovers after throttle drain")
