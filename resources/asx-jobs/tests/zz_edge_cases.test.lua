-- asx-jobs edge cases: wrong arg types, unloaded player, disconnect mid-shift & duty revoke,
-- rate limits, speed-hack rejection, and money conservation.
local spare = 85
local function moveTo(x, y, z)
    Test.setLocalPlayerPos(x, y, z)
    spare = spare + 1
    Test.connectPlayer(spare, "JobSpare" .. spare, ("cta:0000000000000j%02x"):format(spare))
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

Test.advanceTicks(5, 50)
if core("IsPlayerLoaded", 1) ~= true then
    Test.connectPlayer(1, "Worker", "cta:00000000000000d9")
    -- An earlier test file may have dropped player 1 (the taxi meter's driver disconnect), whose
    -- first slot is then taken: make a character in the first free slot.
    local c1
    for slot = 1, 4 do
        local ok, made = core("CreateCharacter", 1, { firstname = "Jo", lastname = "Hart", dob = "1990-01-01", sex = "x", height = 175, slot = slot })
        if ok then
            c1 = made
            break
        end
    end
    core("LoadCharacter", 1, c1)
    Test.advanceTicks(1, 50)
end
Test.connectPlayer(81, "JobUnloaded", "cta:0000000000000j81")
Test.advanceTicks(1, 50)
local cid1 = core("GetPlayerData", 1).citizenid

-- 1. Unloaded player (81) refused on route starts/drops and has no duty perms.
Test.assert(call(81, "asx:jobs:delivery:start").ok == false, "unloaded delivery start refused")
Test.assert(call(81, "asx:jobs:trucking:start").ok == false, "unloaded trucking start refused")
Test.assert(call(81, "asx:jobs:taxi:start").ok == false, "unloaded taxi start refused")
Test.assert(call(81, "asx:jobs:delivery:drop").ok == false, "unloaded drop refused")
Test.assertEq(Test.callServerExport("asx-jobs", "GetRoute", 81), nil, "unloaded GetRoute nil")
Test.assertEq(Test.callServerExport("asx-jobs", "Can", 81, "medical.revive"), false, "unloaded Can false")

-- 2. Wrong argument types on exports (GetRoute, GetDelivery, Can).
local badSrcs = table.pack(nil, "abc", 1.5, -1, 0 / 0, {})
for i = 1, badSrcs.n do
    local s = badSrcs[i]
    Test.assertEq(Test.callServerExport("asx-jobs", "GetRoute", s), nil, "GetRoute bad src=" .. tostring(s))
    Test.assertEq(Test.callServerExport("asx-jobs", "GetDelivery", s), nil, "GetDelivery bad src=" .. tostring(s))
    Test.assertEq(Test.callServerExport("asx-jobs", "Can", s, "medical.revive"), false, "Can bad src=" .. tostring(s))
end
Test.assertEq(Test.callServerExport("asx-jobs", "Can", 1, nil), false, "Can nil perm")
Test.assertEq(Test.callServerExport("asx-jobs", "Can", 1, 123), false, "Can numeric perm")

-- 3. Speed-hack / teleport arrival refused and conserves money (nothing paid).
pause(1.2)
moveTo(0.0, 0.0, 0.0) -- far away from Harbor stops (~6300 m)
local st = call(1, "asx:jobs:delivery:start")
Test.assert(st.ok == true, "started delivery from origin")
local stop = st.shift.stop
local bank0 = core("GetMoney", 1, "bank")
-- Teleport 6300 m instantaneously (far above 45 m/s maxSpeed) -> must cancel shift and pay $0!
moveTo(stop.x, stop.y, stop.z)
pause(0.35)
local fast = call(1, "asx:jobs:delivery:drop")
Test.assert(not fast.ok and fast.error == "this stop could not be confirmed", "teleport drop rejected: " .. tostring(fast.error))
Test.assertEq(core("GetMoney", 1, "bank"), bank0, "no money created on teleport drop")
Test.assertEq(Test.callServerExport("asx-jobs", "GetRoute", 1), nil, "shift ended on teleport drop")

-- 4. Disconnect mid-shift & while holding duty permission: both shift and ACE permission revoked!
core("SetJob", 1, "ambulance", 1)
core("SetDuty", 1, true)
Test.advanceTicks(2, 50)
Test.assertEq(Test.callServerExport("asx-jobs", "Can", 1, "medical.revive"), true, "has duty perm before drop")
pause(1.2)
Test.assert(call(1, "asx:jobs:delivery:start").ok == true, "shift active before drop")
Test.assert(Test.callServerExport("asx-jobs", "GetRoute", 1) ~= nil, "route tracked before drop")

Test.callServerExport("asx-core", "AsxEngineEmit", "playerDropped", 1, "disconnected")
Test.advanceTicks(2, 50)
Test.assertEq(Test.callServerExport("asx-jobs", "GetRoute", 1), nil, "shift cleared on disconnect")
Test.assertEq(Test.callServerExport("asx-jobs", "Can", 1, "medical.revive"), false, "duty perm revoked on disconnect")
Test.assert(call(1, "asx:jobs:delivery:drop").ok == false, "drop refused after disconnect")
Test.assert(core("LoadCharacter", 1, cid1) == true, "reloaded worker")
Test.advanceTicks(1, 50)
Test.assertEq(core("GetMoney", 1, "bank"), bank0, "bank conserved across disconnect")

-- 5. Rate limit on asx:jobs:route (4 per 1s) and recovery.
pause(1.2)
local hitThrottle = false
for _ = 1, 8 do
    local rt = call(1, "asx:jobs:delivery:drop")
    if not rt.ok and rt.error == "slow down" then
        hitThrottle = true
        break
    end
end
Test.assert(hitThrottle == true, "jobs route throttle triggered")
pause(1.2)
Test.assert(call(1, "asx:jobs:delivery:start").ok == true, "jobs recovers after throttle drain")
call(1, "asx:jobs:delivery:stop")
