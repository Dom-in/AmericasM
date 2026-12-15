-- Cost: money calls into asx-core stay cheap with a long bank history. In the game a withdrawal
-- was stopped by the 2 ms request limit; this keeps the Lua side of it far below that.
local function core(name, ...)
    local r = Test.callServerExport("asx-core", name, ...)
    if type(r) == "table" and type(r.ok) == "boolean" then
        return r.ok, r.ok and r.value or r.error
    end
    return r
end

Test.advanceTicks(10, 50)
Test.connectPlayer(7, "Cost", "cta:00000000000000e7")
local _, cid = core("CreateCharacter", 7, { firstname = "Cos", lastname = "Ting", dob = "1990-01-01", sex = "x", height = 175, slot = 1 })
Test.assert(core("LoadCharacter", 7, cid) == true, "loaded")
Test.assert(core("AddMoney", 7, "cash", 100000, "test") == true, "cash")
-- A long history: 200 moves between cash and bank.
for i = 1, 200 do
    core("MoveMoney", 7, i % 2 == 1 and "cash" or "bank", i % 2 == 1 and "bank" or "cash", 10, "history")
    if i % 10 == 0 then
        Test.advanceTicks(1, 50)
    end
end
Test.advanceTicks(1, 50)

local worst, total = 0, 0
for i = 1, 20 do
    local t = os.clock()
    local ok = core("MoveMoney", 7, i % 2 == 1 and "cash" or "bank", i % 2 == 1 and "bank" or "cash", 5, "timed")
    local spent = (os.clock() - t) * 1000
    Test.assert(ok == true, "move " .. i)
    worst, total = math.max(worst, spent), total + spent
    Test.advanceTicks(1, 50)
end
print(("[cost] MoveMoney with 200 rows of history: mean %.3f ms, worst %.3f ms (database included)"):format(total / 20, worst))
Test.assert(total / 20 < 1.0, ("a money move costs %.3f ms on average"):format(total / 20))
Test.assert(worst < 2.0, ("the slowest money move took %.3f ms"):format(worst))

-- A call the engine stops part-way leaves its character lock taken. The next tick it must be
-- released, not answer "busy" for that character until a restart (seen in the game after a
-- stopped withdrawal: the purchases, delivery and character pick that followed all said busy).
Test.assert(Test.callServerExport("asx-core", "AsxTestLeakLock", "char:" .. cid) == true, "lock left behind")
local okBusy, why = core("MoveMoney", 7, "cash", "bank", 1, "same tick")
Test.assert(okBusy == false and why == "busy", "the same tick still sees the lock: " .. tostring(why))
Test.advanceTicks(2, 50)
Test.assert(core("MoveMoney", 7, "cash", "bank", 1, "next tick") == true, "a later tick is no longer busy")
