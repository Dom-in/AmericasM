-- asx-livecheck edge cases: disabled-by-default guard, wrong arg types, unloaded player,
-- disconnect safety, repeated callback safety, and zero money creation when disabled.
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

Test.advanceTicks(30, 50)
Test.connectPlayer(1, "LiveUser", "cta:0000000000000l01")
Test.connectPlayer(81, "LiveUnloaded", "cta:0000000000000l81")
local okC, cid1 = core("CreateCharacter", 1, { firstname = "Liv", lastname = "Check", dob = "1990-01-01", sex = "x", height = 170, slot = 1 })
Test.assert(okC and core("LoadCharacter", 1, cid1) == true, "player 1 loaded")
Test.advanceTicks(1, 50)

local bank0 = core("GetMoney", 1, "bank")
local cash0 = core("GetMoney", 1, "cash")

-- 1. Disabled by default (asx_livecheck convar != "1"): every mutating callback refuses cleanly.
Test.assertEq(call(1, "asx:livecheck:enabled"), false, "livecheck disabled by default")
Test.assertEq(call(1, "asx:livecheck:prep"), false, "prep refused when disabled")
Test.assertEq(call(1, "asx:livecheck:tp", 0, 0, 0, 0), false, "tp refused when disabled")
Test.assertEq(call(1, "asx:livecheck:remember"), false, "remember refused when disabled")
Test.assertEq(call(1, "asx:livecheck:compare"), false, "compare refused when disabled")

-- 2. Wrong argument types (nil, strings, floats, NaN, overflow, tables) never crash.
local badCoords = table.pack(nil, "abc", 1.5, 0 / 0, 1 / 0, -1 / 0, 9999999, {})
for i = 1, badCoords.n do
    Test.assertEq(call(1, "asx:livecheck:tp", badCoords[i], badCoords[i], badCoords[i], badCoords[i]), false, "tp bad args #" .. i)
end
Test.triggerServerEvent(1, "asx:livecheck:log", nil)
Test.triggerServerEvent(1, "asx:livecheck:log", 12345)
Test.triggerServerEvent(1, "asx:livecheck:log", string.rep("line\n", 100))
Test.advanceTicks(2, 50)

-- 3. Unloaded player (81) handled safely on every callback and event.
Test.assertEq(call(81, "asx:livecheck:enabled"), false, "unloaded enabled false")
Test.assertEq(call(81, "asx:livecheck:prep"), false, "unloaded prep false")
Test.assertEq(call(81, "asx:livecheck:remember"), false, "unloaded remember false")
Test.assertEq(call(81, "asx:livecheck:compare"), false, "unloaded compare false")
Test.triggerServerEvent(81, "asx:livecheck:log", "hello from unloaded")
Test.advanceTicks(1, 50)

-- 4. Disconnect mid-action: post-drop callbacks remain safe and balances conserved.
Test.callServerExport("asx-core", "AsxEngineEmit", "playerDropped", 1, "disconnected")
Test.advanceTicks(2, 50)
Test.assertEq(call(1, "asx:livecheck:prep"), false, "prep false after drop")
Test.assertEq(call(1, "asx:livecheck:remember"), false, "remember false after drop")
Test.assert(core("LoadCharacter", 1, cid1) == true, "reloaded player 1")
Test.advanceTicks(1, 50)

-- 5. Conservation invariant: disabled prep NEVER creates money ($250k) or changes job!
Test.assertEq(core("GetMoney", 1, "bank"), bank0, "bank conserved (prep did not mint money)")
Test.assertEq(core("GetMoney", 1, "cash"), cash0, "cash conserved")
Test.assertEq(core("GetPlayerData", 1).job.name, "unemployed", "job untouched when disabled")

-- 6. Repeated burst of calls does not leak or wedge server.
for _ = 1, 15 do
    Test.assertEq(call(1, "asx:livecheck:enabled"), false, "burst enabled ok")
end
