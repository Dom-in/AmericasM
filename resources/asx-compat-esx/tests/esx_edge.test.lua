-- Extended ESX parity + edge cases: core helpers, timeouts, wrong argument types,
-- unloaded player, disconnect mid-action, callback rate limit, conservation.
local function core(name, ...)
    local r = Test.callServerExport("asx-core", name, ...)
    if type(r) == "table" and type(r.ok) == "boolean" then
        return r.ok, r.ok and r.value or r.error
    end
    return r
end

local function pause(seconds)
    local t = os.clock()
    while os.clock() - t < seconds do end
end

Test.advanceTicks(5, 50)
-- Player 1 may already be loaded by esx.test.lua; ensure loaded when run standalone.
if core("IsPlayerLoaded", 1) ~= true then
    Test.connectPlayer(1, "Esx", "cta:00000000000000e1")
    local okC, cid = core("CreateCharacter", 1, { firstname = "Erin", lastname = "Sx", dob = "1992-06-01", sex = "f", height = 165, slot = 1 })
    Test.assert(okC == true, "setup char: " .. tostring(cid))
    Test.assert(core("LoadCharacter", 1, cid) == true, "setup load")
end
Test.advanceTicks(2, 50)

-- 1. Extended ESX.* and xPlayer.* parity checks (core/math/table/meta/useitem/notifications).
local r = Test.callServerExport("asx-compat-esx", "ParityTest", 1, "core")
Test.assert(r.ok == true, "parity core: " .. table.concat(r.failures or {}, "; "))
Test.assert(r.checks >= 40, "all core parity checks ran: " .. tostring(r.checks))

-- 2. ESX.SetTimeout / ESX.ClearTimeout.
Test.advanceTicks(1, 50)
r = Test.callServerExport("asx-compat-esx", "ParityTest", 1, "timeout_start")
Test.assert(r.ok == true, "timeout start: " .. table.concat(r.failures or {}, "; "))
Test.advanceTicks(4, 50)
r = Test.callServerExport("asx-compat-esx", "ParityTest", 1, "timeout_check")
Test.assert(r.ok == true, "timeout check: " .. table.concat(r.failures or {}, "; "))

-- 3. Wrong argument types & conservation invariants via ParityTest edges.
Test.advanceTicks(1, 50)
local cashBefore = core("GetMoney", 1, "cash")
local bankBefore = core("GetMoney", 1, "bank")
r = Test.callServerExport("asx-compat-esx", "ParityTest", 1, "edges")
Test.assert(r.ok == true, "parity edges: " .. table.concat(r.failures or {}, "; "))
Test.assertEq(core("GetMoney", 1, "cash"), cashBefore, "cash conserved after bad ESX calls")
Test.assertEq(core("GetMoney", 1, "bank"), bankBefore, "bank conserved after bad ESX calls")

-- 4. Unloaded player: connected with no character loaded.
Test.connectPlayer(50, "Unloaded", "cta:0000000000000e50")
Test.advanceTicks(1, 50)
Test.assertEq(Test.callServerExport("asx-compat-esx", "Call", "GetMoney", 50, "cash"), nil, "unloaded player has nil money")
local addUnloaded = Test.callServerExport("asx-compat-esx", "Call", "AddMoney", 50, "cash", 100, "test")
Test.assert(type(addUnloaded) == "table" and addUnloaded.ok == false, "AddMoney refused for unloaded player")
local stUnloaded = Test.callServerExport("asx-compat-esx", "SelfTest", 50)
Test.assert(stUnloaded.ok == false, "SelfTest fails cleanly for unloaded player")

-- 5. Disconnect mid-action: balance saved, subsequent ESX calls refused, reload preserves balance.
Test.connectPlayer(51, "Dropper", "cta:0000000000000e51")
local ok51, cid51 = core("CreateCharacter", 51, { firstname = "Dan", lastname = "Drop", dob = "1990-02-02", sex = "m", height = 180, slot = 1 })
Test.assert(ok51 == true and core("LoadCharacter", 51, cid51) == true, "player 51 loaded")
Test.advanceTicks(1, 50)
local add51 = Test.callServerExport("asx-compat-esx", "Call", "AddMoney", 51, "bank", 333, "bonus")
Test.assert(type(add51) == "table" and add51.ok == true, "credit before drop")
local expectedBank = core("GetMoney", 51, "bank")
Test.callServerExport("asx-core", "AsxEngineEmit", "playerDropped", 51, "disconnected")
Test.advanceTicks(2, 50)
Test.assertEq(Test.callServerExport("asx-compat-esx", "Call", "IsPlayerLoaded", 51), false, "unloaded on drop")
local afterDrop = Test.callServerExport("asx-compat-esx", "Call", "AddMoney", 51, "bank", 999, "late")
Test.assert(type(afterDrop) == "table" and afterDrop.ok == false, "credit refused after drop")
Test.assert(core("LoadCharacter", 51, cid51) == true, "reloaded after drop")
Test.assertEq(core("GetMoney", 51, "bank"), expectedBank, "bank conserved across disconnect")

-- 6. Callback rate limit on ESX.RegisterServerCallback (10 per 5s window).
pause(1.2)
local throttled = false
for i = 1, 15 do
    Test.advanceTicks(1, 50)
    local ok, payload = Test.awaitCallback(1, "asx-compat-esx:echo", "v" .. i)
    Test.assert(ok == true, "echo did not error")
    if payload == nil then
        throttled = true
        break
    end
end
Test.assert(throttled == true, "ESX server callback rate limit triggered")
pause(1.2)
Test.advanceTicks(1, 50)
local okAfter, afterPayload = Test.awaitCallback(1, "asx-compat-esx:echo", "ok")
Test.assert(okAfter == true and type(afterPayload) == "table" and afterPayload.values[1] == "ok", "callback recovers after throttle drain")
