-- Selection -> registration -> arrival -> logout -> select -> delete, through the same callbacks the
-- interfaces use.
local function core(name, ...)
    return Test.callServerExport("asx-core", name, ...)
end

-- Each request is its own server tick, as when a person clicks: asx-core may make 8 database
-- calls per tick, shared by every resource that calls its exports in that tick.
local awaitCallback = Test.awaitCallback
Test.awaitCallback = function(...)
    Test.advanceTicks(1, 50)
    return awaitCallback(...)
end

Test.advanceTicks(30, 50)
Test.connectPlayer(1, "Flow", "cta:00000000000000f1")
Test.connectPlayer(2, "Other", "cta:00000000000000f2")

-- Registration needs the selection screen first.
local ok, res = Test.awaitCallback(2, "asx:identity:create", { firstname = "Ann", lastname = "Lee", dob = "1990-01-01", sex = "f", height = 160, slot = 1 })
Test.assert(ok and res.ok == false, "cannot register without the selection screen")

local okL, list = Test.awaitCallback(1, "asx:multichar:list")
Test.assert(okL and type(list) == "table", "selection opens")
Test.assertEq(list.maxSlots, 4, "four slots")
Test.assertEq(#list.characters, 0, "no characters yet")
Test.assertEq(list.selectionBucket, 20001, "private selection bucket")
Test.assert(Test.callServerExport("asx-multichar", "IsSelecting", 1) == true, "player is selecting")

local _, bad = Test.awaitCallback(1, "asx:identity:create", { firstname = "<b>", lastname = "Lee", dob = "1990-01-01", sex = "f", height = 160, slot = 1 })
Test.assert(bad.ok == false and type(bad.error) == "string", "bad name refused with a reason")

local _, created = Test.awaitCallback(1, "asx:identity:create", { firstname = "Ann", lastname = "Lee", dob = "1990-01-01", sex = "f", height = 160, slot = 1 })
Test.assert(created.ok == true, "registered: " .. tostring(created.error))
Test.assert(type(created.citizenid) == "string" and #created.citizenid == 8, "citizen id issued")
local _, twice = Test.awaitCallback(1, "asx:identity:create", { firstname = "Bea", lastname = "Lee", dob = "1990-01-01", sex = "f", height = 160, slot = 2 })
Test.assert(twice.ok == false, "one pending registration at a time")

local _, arrived = Test.awaitCallback(1, "asx:identity:spawn", "nowhere")
Test.assert(arrived.ok == true, "arrived: " .. tostring(arrived.error))
Test.assert(core("IsPlayerLoaded", 1) == true, "character loaded")
Test.assert(Test.callServerExport("asx-multichar", "IsSelecting", 1) == false, "selection ended")
local _, again = Test.awaitCallback(1, "asx:identity:spawn", "nowhere")
Test.assert(again.ok == false, "cannot arrive twice")
local _, sel = Test.awaitCallback(1, "asx:multichar:select", created.citizenid)
Test.assert(sel.ok == false, "cannot select while playing")

-- Logout (as /logout does) and pick the character again.
Test.assert(core("UnloadCharacter", 1, "switch").ok == true, "logged out")
Test.awaitCallback(1, "asx:multichar:list")
local _, picked = Test.awaitCallback(1, "asx:multichar:select", created.citizenid)
Test.assert(picked.ok == true, "selected again: " .. tostring(picked.error))
Test.assertEq(core("GetPlayerData", 1).firstname, "Ann", "same character")

-- Deleting needs the exact name typed and the character not in use.
core("UnloadCharacter", 1, "switch")
local _, relist = Test.awaitCallback(1, "asx:multichar:list")
Test.assert(relist.error == nil, "selection reopened: " .. tostring(relist.error))
local _, wrong = Test.awaitCallback(1, "asx:multichar:delete", created.citizenid, "Ann")
Test.assert(wrong.ok == false, "partial name refused")
local _, theirs = Test.awaitCallback(2, "asx:multichar:delete", created.citizenid, "Ann Lee")
Test.assert(theirs.ok == false, "another player cannot delete it")
local _, gone = Test.awaitCallback(1, "asx:multichar:delete", created.citizenid, "  ann lee ")
Test.assert(gone.ok == true, "deleted: " .. tostring(gone.error))
Test.assertEq(#gone.list.characters, 0, "list refreshed after delete")

-- Client side: the loaded event reaches imports.lua and the core client export.
Test.triggerClientEvent("asx:playerLoaded", { citizenid = "X", accounts = { cash = 1, bank = 2, black_money = 0 }, job = {}, metadata = {} })
Test.assert(Test.callClientExport("asx-core", "IsPlayerLoaded") == true, "client knows the character")
Test.triggerClientEvent("asx:playerLogout", "X")
Test.assert(Test.callClientExport("asx-core", "IsPlayerLoaded") == false, "client forgets it on logout")
