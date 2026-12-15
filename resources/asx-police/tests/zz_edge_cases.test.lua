-- asx-police edge cases: wrong arg types, unloaded player, disconnect while cuffed/escorted/jailed,
-- rate limits, and fine/billing conservation invariants.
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
        res = Test.callServerExport("asx-police", "AsxWirePeek", res.__asxParts)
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
if core("IsPlayerLoaded", 1) ~= true then
    Test.connectPlayer(1, "Officer", "cta:00000000000000f1")
    local _, c1 = core("CreateCharacter", 1, { firstname = "Rosa", lastname = "Vance", dob = "1985-04-04", sex = "f", height = 168, slot = 1 })
    core("LoadCharacter", 1, c1)
end
if core("IsPlayerLoaded", 2) ~= true then
    Test.connectPlayer(2, "Suspect", "cta:00000000000000f2")
    local _, c2 = core("CreateCharacter", 2, { firstname = "Milo", lastname = "Brandt", dob = "1993-09-09", sex = "m", height = 181, slot = 1 })
    core("LoadCharacter", 2, c2)
end
Test.connectPlayer(81, "PolUnloaded", "cta:0000000000000p81")
Test.advanceTicks(1, 50)

core("SetJob", 1, "police", 2)
core("SetDuty", 1, true)
Test.advanceTicks(2, 50)
local cid2 = core("GetPlayerData", 2).citizenid

-- 1. Unloaded player (81) refused everywhere.
Test.assert(call(81, "asx:police:cuff").ok == false, "unloaded cuff refused")
Test.assert(call(81, "asx:police:call", "911", "Help me").ok == false, "unloaded 911 refused")
Test.assert(call(81, "asx:police:mdt:open").ok == false, "unloaded mdt open refused")
Test.assert(call(81, "asx:police:mdt:search", "Milo").ok == false, "unloaded mdt search refused")
Test.assert(call(81, "asx:police:unjail", cid2).ok == false, "unloaded unjail refused")

-- 2. Wrong argument types on exports, fines, jail, dispatch, MDT.
Test.assertEq(Test.callServerExport("asx-police", "IsCuffed", nil), false, "IsCuffed nil")
Test.assertEq(Test.callServerExport("asx-police", "IsCuffed", "abc"), false, "IsCuffed string")
Test.assertEq(Test.callServerExport("asx-police", "JailedUntil", nil), 0, "JailedUntil nil")
Test.assertEq(Test.callServerExport("asx-police", "JailedUntil", "abc"), 0, "JailedUntil string")
Test.assertEq(Test.callServerExport("asx-police", "Alert", "test", "bad", 0, 0, "msg"), 0, "Alert bad coords")
Test.assertEq(Test.callServerExport("asx-police", "Alert", "test", nil, nil, nil, "msg"), 0, "Alert nil coords")

local billsBefore = #(Test.callServerExport("asx-billing", "GetBills", cid2).toPay or {})
pause(2.2)
local badFines = table.pack(nil, "abc", 1.5, 0, -100, 0 / 0, 1 / 0, 30000, {})
for i = 1, badFines.n do
    if i % 5 == 0 then pause(2.1) end
    Test.assert(call(1, "asx:police:fine", badFines[i], "Speeding").ok == false, "fine rejects amount=" .. tostring(badFines[i]))
end
pause(2.1)
Test.assert(call(1, "asx:police:fine", 100, nil).ok == false, "fine rejects nil reason")
Test.assert(call(1, "asx:police:fine", 100, 123).ok == false, "fine rejects numeric reason")
Test.assert(call(1, "asx:police:fine", 100, "  ").ok == false, "fine rejects blank reason")
-- Conservation: zero bills created by invalid fines.
Test.assertEq(#(Test.callServerExport("asx-billing", "GetBills", cid2).toPay or {}), billsBefore, "no bills created on invalid fines")

-- Bad jail minutes, bad dispatch calls, bad MDT inputs.
pause(2.1)
local badMins = table.pack(nil, "abc", 1.5, 0, -5, 61, 0 / 0, 1 / 0)
for i = 1, badMins.n do
    if i % 5 == 0 then pause(2.1) end
    Test.assert(call(1, "asx:police:jail", badMins[i]).ok == false, "jail rejects min=" .. tostring(badMins[i]))
end
Test.assert(call(1, "asx:police:call", nil, "hi").ok == false, "call rejects nil kind")
Test.assert(call(1, "asx:police:call", "invalid", "hi").ok == false, "call rejects unknown kind")
Test.assert(call(2, "asx:police:call", "911", nil).ok == false, "911 rejects nil text")
Test.assert(call(2, "asx:police:call", "911", 123).ok == false, "911 rejects numeric text")

pause(2.1)
Test.assert(call(1, "asx:police:mdt:search", nil).ok == false, "mdt search nil")
Test.assert(call(1, "asx:police:mdt:search", 123).ok == false, "mdt search number")
Test.assert(call(1, "asx:police:mdt:person", nil).ok == false, "mdt person nil")
Test.assert(call(1, "asx:police:mdt:person", "bad!").ok == false, "mdt person bad chars")
Test.assert(call(1, "asx:police:mdt:plate", nil).ok == false, "mdt plate nil")
Test.assert(call(1, "asx:police:mdt:plate", 123).ok == false, "mdt plate number")
pause(2.1)
Test.assert(call(1, "asx:police:mdt:warrant", cid2, nil).ok == false, "mdt warrant nil reason")
Test.assert(call(1, "asx:police:mdt:clear", "abc").ok == false, "mdt clear string id")
Test.assert(call(1, "asx:police:mdt:clear", 1.5).ok == false, "mdt clear float id")
Test.assert(call(1, "asx:police:mdt:report", nil, "body").ok == false, "mdt report nil title")
Test.assert(call(1, "asx:police:mdt:report", "Title", "Body text", "bad!").ok == false, "mdt report bad subject")
Test.assert(call(1, "asx:police:mdt:read", "abc").ok == false, "mdt read string id")
Test.assert(call(1, "asx:police:unjail", nil).ok == false, "unjail nil cid")

-- 3. Disconnect while cuffed & escorted: suspect state cleaned up cleanly; reconnecting does not stay stuck cuffed.
pause(2.1)
if not Test.callServerExport("asx-police", "IsCuffed", 2) then
    Test.assert(call(1, "asx:police:cuff").ok == true, "cuffed suspect")
end
Test.assert(call(1, "asx:police:escort").ok == true, "escorting suspect")
Test.callServerExport("asx-core", "AsxEngineEmit", "playerDropped", 2, "disconnected")
Test.advanceTicks(3, 50)
Test.assertEq(Test.callServerExport("asx-police", "IsCuffed", 2), false, "cuffs cleared on suspect disconnect")
Test.assert(core("LoadCharacter", 2, cid2) == true, "suspect reloaded")
Test.advanceTicks(2, 50)

-- 4. Rate limit on asx:police (6 per 2s) and asx:police:mdt (8 per 2s) + recovery.
pause(2.1)
local hitPol = false
for _ = 1, 10 do
    local r = call(1, "asx:police:fine", 0, "bad")
    if not r.ok and r.error == "slow down" then
        hitPol = true
        break
    end
end
Test.assert(hitPol == true, "police action throttle triggered")

pause(2.1)
local hitMdt = false
for _ = 1, 12 do
    local r = call(1, "asx:police:mdt:read", 999999)
    if not r.ok and r.error == "slow down" then
        hitMdt = true
        break
    end
end
Test.assert(hitMdt == true, "police mdt throttle triggered")
pause(2.1)
Test.assert(call(1, "asx:police:mdt:reports").ok == true, "mdt recovers after throttle drain")
