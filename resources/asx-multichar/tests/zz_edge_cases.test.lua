-- asx-multichar edge cases: wrong arg types, unloaded/non-selecting player,
-- disconnect mid-selection, rate limits, and character/money conservation.
local function pause(seconds)
    local t = os.clock()
    while os.clock() - t < seconds do end
end
local function call(src, name, ...)
    Test.advanceTicks(1, 50)
    local ok, res = Test.awaitCallback(src, name, ...)
    Test.assert(ok, name .. " raised: " .. tostring(res))
    if type(res) == "table" and res.__asxParts ~= nil then
        res = Test.callServerExport(res.from, "AsxWirePeek", res.__asxParts)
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
Test.connectPlayer(80, "MultiEdge", "cta:0000000000000m80")
Test.connectPlayer(81, "NotSelecting", "cta:0000000000000m81")
Test.connectPlayer(82, "DropSel", "cta:0000000000000m82")
Test.advanceTicks(1, 50)

local okC, cid = core("CreateCharacter", 80, { firstname = "Maya", lastname = "Voss", dob = "1992-05-05", sex = "f", height = 170, slot = 1 })
Test.assert(okC == true, "created char for 80: " .. tostring(cid))

-- 1. Unloaded / non-selecting player (81 never opened selection).
Test.assertEq(Test.callServerExport("asx-multichar", "IsSelecting", 81), false, "81 not selecting")
Test.assertEq(Test.callServerExport("asx-multichar", "CharacterCount", 81), nil, "81 nil char count")
local r = call(81, "asx:multichar:select", cid)
Test.assert(not r.ok and r.error == "not selecting", "non-selecting select refused")
r = call(81, "asx:multichar:delete", cid, "Maya Voss")
Test.assert(not r.ok and r.error == "not selecting", "non-selecting delete refused")

-- 2. Wrong argument types on exports & callbacks.
Test.assertEq(Test.callServerExport("asx-multichar", "IsSelecting", nil), false, "IsSelecting nil")
Test.assertEq(Test.callServerExport("asx-multichar", "IsSelecting", "abc"), false, "IsSelecting string")
Test.assertEq(Test.callServerExport("asx-multichar", "IsSelecting", 1.5), false, "IsSelecting float")
Test.assertEq(Test.callServerExport("asx-multichar", "CharacterCount", nil), nil, "CharacterCount nil")
Test.assertEq(Test.callServerExport("asx-multichar", "CharacterCount", "abc"), nil, "CharacterCount string")

pause(1.1)
r = call(80, "asx:multichar:list")
Test.assert(r.error == nil and #r.characters == 1, "80 opened selection")
local badCids = table.pack(nil, 123, 1.5, {}, "NOSUCH99")
for i = 1, badCids.n do
    local badCid = badCids[i]
    pause(0.3)
    local rs = call(80, "asx:multichar:select", badCid)
    Test.assert(not rs.ok, "select rejects bad cid: " .. tostring(badCid))
end
local badNames = table.pack(nil, 123, 1.5, {}, "", "Maya")
for i = 1, badNames.n do
    local badName = badNames[i]
    pause(0.3)
    local rd = call(80, "asx:multichar:delete", cid, badName)
    Test.assert(not rd.ok, "delete rejects bad name: " .. tostring(badName))
end
pause(0.3)
Test.assert(not call(80, "asx:multichar:delete", nil, "Maya Voss").ok, "delete rejects nil cid")
pause(0.3)
Test.assert(not call(80, "asx:multichar:delete", 123, "Maya Voss").ok, "delete rejects numeric cid")

-- Conservation: failed deletes left the character intact with starting money.
pause(1.1)
r = call(80, "asx:multichar:list")
Test.assert(r.error == nil and #r.characters == 1 and r.characters[1].citizenid == cid, "character preserved after failed deletes")
Test.assertEq(r.characters[1].cash, 500, "starting cash preserved")
Test.assertEq(r.characters[1].bank, 5000, "starting bank preserved")

-- 3. Disconnect mid-selection clears selecting state cleanly.
pause(1.1)
r = call(82, "asx:multichar:list")
Test.assert(r.error == nil, "82 opened selection")
Test.assertEq(Test.callServerExport("asx-multichar", "IsSelecting", 82), true, "82 is selecting")
Test.callServerExport("asx-multichar", "AsxEngineEmit", "playerDropped", 82, "disconnected")
Test.advanceTicks(2, 50)
Test.assertEq(Test.callServerExport("asx-multichar", "IsSelecting", 82), false, "82 selection cleared on drop")
Test.assertEq(Test.callServerExport("asx-multichar", "CharacterCount", 82), nil, "82 char count cleared on drop")
r = call(82, "asx:multichar:select", cid)
Test.assert(not r.ok and r.error == "not selecting", "post-drop select refused")

-- 4. Rate limit on asx:multichar:list (8 per 2s) and recovery after busy-wait.
pause(1.1)
local throttled = false
for _ = 1, 12 do
    local rl = call(80, "asx:multichar:list")
    if rl and rl.error == "slow down" then
        throttled = true
        break
    end
end
Test.assert(throttled == true, "multichar list throttle triggered")
pause(1.1)
r = call(80, "asx:multichar:list")
Test.assert(r.error == nil and #r.characters == 1, "multichar list recovers after throttle drain")
