-- asx-banking edge cases: wrong arg types, unloaded player, disconnect mid-action,
-- rate limits, and personal + company money conservation invariants.
local spare = 85
local function moveTo(x, y, z)
    Test.setLocalPlayerPos(x, y, z)
    spare = spare + 1
    Test.connectPlayer(spare, "BankSpare" .. spare, ("cta:0000000000000b%02x"):format(spare))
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
        res = Test.callServerExport("asx-banking", "AsxWirePeek", res.__asxParts)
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
    Test.connectPlayer(1, "Ann", "cta:00000000000000d1")
    local _, c1 = core("CreateCharacter", 1, { firstname = "Ann", lastname = "Holt", dob = "1990-01-01", sex = "f", height = 165, slot = 1 })
    core("LoadCharacter", 1, c1)
end
if core("IsPlayerLoaded", 2) ~= true then
    Test.connectPlayer(2, "Ben", "cta:00000000000000d2")
    local _, c2 = core("CreateCharacter", 2, { firstname = "Ben", lastname = "Ortiz", dob = "1990-01-01", sex = "m", height = 180, slot = 1 })
    core("LoadCharacter", 2, c2)
end
Test.connectPlayer(81, "BankUnloaded", "cta:0000000000000b81")
Test.advanceTicks(1, 50)

local cid1 = core("GetPlayerData", 1).citizenid
local cid2 = core("GetPlayerData", 2).citizenid
core("SetJob", 1, "police", 4) -- boss so we can test company edges too
moveTo(-5352.0, 3476.5, 66.8) -- harbor_central

local function totalMoney()
    return core("GetMoney", 1, "cash") + core("GetMoney", 1, "bank")
        + core("GetMoney", 2, "cash") + core("GetMoney", 2, "bank")
        + (core("GetSocietyMoney", "police") or 0)
end
local sum0 = totalMoney()

-- 1. Unloaded player (81) refused on every callback.
Test.assert(call(81, "asx:banking:open", "harbor_central").ok == false, "unloaded open refused")
Test.assert(call(81, "asx:banking:deposit", "harbor_central", 10).ok == false, "unloaded deposit refused")
Test.assert(call(81, "asx:banking:withdraw", "harbor_central", 10).ok == false, "unloaded withdraw refused")
Test.assert(call(81, "asx:banking:transfer", "harbor_central", cid1, 10).ok == false, "unloaded transfer refused")
Test.assert(call(81, "asx:banking:history", "harbor_central", "personal").ok == false, "unloaded history refused")
Test.assert(call(81, "asx:banking:company", "harbor_central", "deposit", 10).ok == false, "unloaded company refused")

-- 2. Wrong argument types (strings, floats, nil, negative/NaN/overflow, invalid place/direction).
pause(2.5)
local badPlaces = table.pack(nil, 123, {}, "no_such_bank")
for i = 1, badPlaces.n do
    pause(0.4)
    Test.assert(call(1, "asx:banking:open", badPlaces[i]).ok == false, "open rejects place=" .. tostring(badPlaces[i]))
end
local badAmts = table.pack(nil, "abc", "", 1.5, "1.5", 0, -50, 0 / 0, 1 / 0, -1 / 0, 2000000000, {})
for i = 1, badAmts.n do
    local v = badAmts[i]
    pause(0.4)
    Test.assert(call(1, "asx:banking:deposit", "harbor_central", v).ok == false, "deposit rejects " .. tostring(v))
    pause(0.4)
    Test.assert(call(1, "asx:banking:withdraw", "harbor_central", v).ok == false, "withdraw rejects " .. tostring(v))
    pause(0.4)
    Test.assert(call(1, "asx:banking:transfer", "harbor_central", cid2, v, "x").ok == false, "transfer rejects " .. tostring(v))
    pause(0.4)
    Test.assert(call(1, "asx:banking:company", "harbor_central", "deposit", v).ok == false, "company rejects " .. tostring(v))
end
local badDirs = table.pack(nil, 123, "steal", "")
for i = 1, badDirs.n do
    pause(0.4)
    Test.assert(call(1, "asx:banking:company", "harbor_central", badDirs[i], 10).ok == false, "company rejects dir=" .. tostring(badDirs[i]))
end
local badTargets = table.pack(nil, {}, "SHORT", "bad!id!!", -1, 1.5, 99999)
for i = 1, badTargets.n do
    pause(0.4)
    Test.assert(call(1, "asx:banking:transfer", "harbor_central", badTargets[i], 10).ok == false, "transfer rejects target=" .. tostring(badTargets[i]))
end
Test.assertEq(totalMoney(), sum0, "all money strictly conserved after invalid calls")

-- 3. Conservation across valid + overdraft operations.
pause(0.4)
Test.assert(call(1, "asx:banking:withdraw", "harbor_central", 100).ok == true, "withdraw 100")
Test.assertEq(totalMoney(), sum0, "sum conserved after withdraw")
pause(0.4)
Test.assert(call(1, "asx:banking:deposit", "harbor_central", 100).ok == true, "deposit 100")
Test.assertEq(totalMoney(), sum0, "sum conserved after deposit")
pause(0.4)
Test.assert(call(1, "asx:banking:transfer", "harbor_central", cid2, 200, "split").ok == true, "transfer 200")
Test.assertEq(totalMoney(), sum0, "sum conserved after transfer")
pause(0.4)
Test.assert(call(1, "asx:banking:company", "harbor_central", "deposit", 150).ok == true, "company deposit 150")
Test.assertEq(totalMoney(), sum0, "sum conserved after company deposit")
pause(0.4)
Test.assert(call(1, "asx:banking:withdraw", "harbor_central", 9999999).ok == false, "overdraft refused")
Test.assertEq(totalMoney(), sum0, "sum conserved after overdraft")

-- 4. Disconnect mid-banking: post-drop requests refused, reload preserves exact balances.
local cash1Before = core("GetMoney", 1, "cash")
local bank1Before = core("GetMoney", 1, "bank")
Test.callServerExport("asx-core", "AsxEngineEmit", "playerDropped", 1, "disconnected")
Test.advanceTicks(2, 50)
pause(0.4)
Test.assert(call(1, "asx:banking:withdraw", "harbor_central", 10).ok == false, "withdraw refused after drop")
pause(0.4)
Test.assert(call(1, "asx:banking:transfer", "harbor_central", cid2, 10).ok == false, "transfer refused after drop")
Test.assert(core("LoadCharacter", 1, cid1) == true, "reloaded player 1")
Test.advanceTicks(2, 50)
Test.assertEq(core("GetMoney", 1, "cash"), cash1Before, "cash preserved across drop")
Test.assertEq(core("GetMoney", 1, "bank"), bank1Before, "bank preserved across drop")
Test.assertEq(totalMoney(), sum0, "total conserved across drop")

-- 5. Rate limit on asx:banking (8 per 3s) and recovery.
pause(2.5)
local hitThrottle = false
for _ = 1, 14 do
    local rt = call(1, "asx:banking:open", "harbor_central")
    if not rt.ok and rt.error == "slow down" then
        hitThrottle = true
        break
    end
end
Test.assert(hitThrottle == true, "banking throttle triggered")
pause(1.0)
Test.assert(call(1, "asx:banking:open", "harbor_central").ok == true, "banking recovers after throttle drain")
