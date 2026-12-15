-- asx-identity edge cases: wrong arg types, non-selecting/unloaded player,
-- disconnect mid-registration, rate limits, and slot/character conservation.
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
Test.connectPlayer(80, "IdEdge", "cta:0000000000000i80")
Test.connectPlayer(81, "IdNoSel", "cta:0000000000000i81")
Test.connectPlayer(82, "IdDrop", "cta:0000000000000i82")
Test.advanceTicks(1, 50)

-- 1. Unloaded / non-selecting player cannot create or spawn.
local r = call(81, "asx:identity:create", { firstname = "No", lastname = "Sel", dob = "1990-01-01", sex = "m", height = 175, slot = 1 })
Test.assert(not r.ok and r.error == "open character selection first", "create requires selection")
r = call(81, "asx:identity:spawn", "harbor")
Test.assert(not r.ok and r.error == "no new character to place", "spawn requires pending character")

-- 2. Wrong argument types on create & spawn (strings, floats, nil, negative/NaN/overflow).
r = call(80, "asx:multichar:list")
Test.assert(r.error == nil, "80 opened selection")
local badPayloads = table.pack(
    nil,
    "not_a_table",
    123,
    {},
    { firstname = 123, lastname = "Doe", dob = "1990-01-01", sex = "m", height = 175, slot = 1 },
    { firstname = "John", lastname = nil, dob = "1990-01-01", sex = "m", height = 175, slot = 1 },
    { firstname = "John", lastname = "Doe", dob = 19900101, sex = "m", height = 175, slot = 1 },
    { firstname = "John", lastname = "Doe", dob = "1990-01-01", sex = "m", height = 175.5, slot = 1 },
    { firstname = "John", lastname = "Doe", dob = "1990-01-01", sex = "m", height = "tall", slot = 1 },
    { firstname = "John", lastname = "Doe", dob = "1990-01-01", sex = "m", height = 0 / 0, slot = 1 },
    { firstname = "John", lastname = "Doe", dob = "1990-01-01", sex = "m", height = 175, slot = 1.5 },
    { firstname = "John", lastname = "Doe", dob = "1990-01-01", sex = "m", height = 175, slot = 0 },
    { firstname = "John", lastname = "Doe", dob = "1990-01-01", sex = "m", height = 175, slot = -1 },
    { firstname = "John", lastname = "Doe", dob = "1990-01-01", sex = "m", height = 175, slot = "one" },
    { firstname = "John", lastname = "Doe", dob = "1990-01-01", sex = "m", height = 175, slot = 9999 }
)
for i = 1, badPayloads.n do
    pause(0.22)
    local rc = call(80, "asx:identity:create", badPayloads[i])
    Test.assert(not rc.ok, "bad create payload #" .. i .. " refused")
end
-- Conservation: zero characters created by invalid payloads.
Test.assertEq(#core("ListCharacters", 80).characters, 0, "no orphan characters created")

-- 3. Disconnect mid-registration (after create, before spawn): pending cleared, DB consistent.
r = call(82, "asx:multichar:list")
Test.assert(r.error == nil, "82 opened selection")
local created = call(82, "asx:identity:create", { firstname = "Drop", lastname = "Mid", dob = "1990-05-05", sex = "f", height = 165, slot = 1 })
Test.assert(created.ok == true and type(created.citizenid) == "string", "82 created pending char")
Test.callServerExport("asx-identity", "AsxEngineEmit", "playerDropped", 82, "disconnected")
Test.advanceTicks(2, 50)
local spAfterDrop = call(82, "asx:identity:spawn", "nowhere")
Test.assert(not spAfterDrop.ok and spAfterDrop.error == "no new character to place", "pending cleared on drop")
Test.assertEq(core("IsPlayerLoaded", 82), false, "82 not loaded after drop")
Test.assertEq(#core("ListCharacters", 82).characters, 1, "created character preserved cleanly in DB")

-- 4. Rate limit on asx:identity (6 per 1s) and recovery after busy-wait.
pause(1.1)
local throttled = false
for _ = 1, 10 do
    local rs = call(80, "asx:identity:spawn", nil)
    if not rs.ok and rs.error == "slow down" then
        throttled = true
        break
    end
end
Test.assert(throttled == true, "identity throttle triggered")
pause(1.1)
local okReg = call(80, "asx:identity:create", { firstname = "Real", lastname = "Char", dob = "1990-04-04", sex = "m", height = 180, slot = 1 })
Test.assert(okReg.ok == true, "identity recovers after throttle drain: " .. tostring(okReg.error))
pause(1.1)
local okSpawn = call(80, "asx:identity:spawn", 123) -- non-string spawnId still safely falls back to default spawn
Test.assert(okSpawn.ok == true and core("IsPlayerLoaded", 80) == true, "spawned cleanly: " .. tostring(okSpawn.error))
