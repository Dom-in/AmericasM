-- Police: duty checks, cuffs, escort, search, fines, jail (kept across a reconnect), dispatch and the MDT.
local function pause(seconds)
    local t = os.clock()
    while os.clock() - t < seconds do end
end
local function call(src, name, ...)
    pause(0.35)
    Test.advanceTicks(1, 50)
    local ok, res = Test.awaitCallback(src, name, ...)
    Test.assert(ok, name .. " raised: " .. tostring(res))
    if type(res) == "table" and res.__asxParts ~= nil then
        Test.advanceTicks(2, 50)
        local owner, id = "asx-" .. name:match("^asx:([%w]+):"), res.__asxParts
        res = Test.callServerExport(owner, "AsxWirePeek", id)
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

Test.advanceTicks(40, 50)
-- The harness puts new players at the origin, so everyone starts next to each other.
Test.connectPlayer(1, "Officer", "cta:00000000000000f1")
Test.connectPlayer(2, "Suspect", "cta:00000000000000f2")
local _, cop = core("CreateCharacter", 1, { firstname = "Rosa", lastname = "Vance", dob = "1985-04-04", sex = "f", height = 168, slot = 1 })
local _, sus = core("CreateCharacter", 2, { firstname = "Milo", lastname = "Brandt", dob = "1993-09-09", sex = "m", height = 181, slot = 1 })
core("LoadCharacter", 1, cop)
core("LoadCharacter", 2, sus)
Test.advanceTicks(2, 50)

-- Only on-duty police.
local r = call(1, "asx:police:cuff")
Test.assert(not r.ok and r.error == "only the police can do that", "civilians cannot cuff: " .. tostring(r.error))
core("SetJob", 1, "police", 1)
r = call(1, "asx:police:cuff")
Test.assert(not r.ok and r.error == "go on duty first", "off duty cannot cuff")
core("SetDuty", 1, true)
Test.advanceTicks(2, 50)

-- Search needs cuffs; escort and jail too.
r = call(1, "asx:police:search")
Test.assert(not r.ok and r.error == "they must be cuffed or down", "no search without cuffs")
r = call(1, "asx:police:escort")
Test.assert(not r.ok and r.error == "cuff them first", "no escort without cuffs")
r = call(1, "asx:police:cuff")
Test.assert(r.ok and r.cuffed and r.name == "Milo Brandt", "cuffed: " .. tostring(r.error))
Test.assert(Test.callServerExport("asx-police", "IsCuffed", 2), "server knows")
r = call(1, "asx:police:escort")
Test.assert(r.ok and r.escorting, "escorting")
r = call(1, "asx:police:escort")
Test.assert(r.ok and not r.escorting, "let go")
r = call(1, "asx:police:search")
Test.assert(r.ok, "searched: " .. tostring(r.error))

-- Fines go to the company account through billing.
r = call(1, "asx:police:fine", 0, "Speeding")
Test.assert(not r.ok, "no zero fine")
r = call(1, "asx:police:fine", 999999, "Speeding")
Test.assert(not r.ok, "fine over the limit")
r = call(1, "asx:police:fine", 450, "x")
Test.assert(not r.ok and r.error == "add a reason", "fine needs a reason")
r = call(1, "asx:police:fine", 450, "Speeding on Harbor Road")
Test.assert(r.ok and r.amount == 450, "fined: " .. tostring(r.error))
local bills = Test.callServerExport("asx-billing", "GetBills", sus)
Test.assert(type(bills) == "table" and bills.toPay[1] and bills.toPay[1].amount == 450, "the fine is a bill to pay")

-- Jail: time limits, cuffs come off, the time is stored on the character.
r = call(1, "asx:police:jail", 0)
Test.assert(not r.ok, "no zero jail time")
r = call(1, "asx:police:jail", 61)
Test.assert(not r.ok, "jail time over the limit")
r = call(1, "asx:police:jail", 5)
Test.assert(r.ok and r.minutes == 5, "jailed: " .. tostring(r.error))
Test.assert(not Test.callServerExport("asx-police", "IsCuffed", 2), "cuffs off in the cell")
local untilAt = Test.callServerExport("asx-police", "JailedUntil", 2)
Test.assert(untilAt > os.time() + 240, "about five minutes")
Test.assertEq(core("GetMetadata", 2, "jailed"), untilAt, "stored on the character")

-- Leaving does not end the sentence.
core("UnloadCharacter", 2)
Test.advanceTicks(2, 50)
Test.assertEq(Test.callServerExport("asx-police", "JailedUntil", 2), 0, "forgotten while away")
core("LoadCharacter", 2, sus)
Test.advanceTicks(2, 50)
Test.assertEq(Test.callServerExport("asx-police", "JailedUntil", 2), untilAt, "back in jail after the reconnect")
r = call(1, "asx:police:unjail", sus)
Test.assert(r.ok, "released early: " .. tostring(r.error))
Test.assertEq(Test.callServerExport("asx-police", "JailedUntil", 2), 0, "free")
Test.assertEq(core("GetMetadata", 2, "jailed"), 0, "cleared on the character")

-- Dispatch: 911 from anyone (with a cooldown), backup only from officers.
r = call(2, "asx:police:call", "911", "Shots near the market")
Test.assert(r.ok and r.officers == 1, "the officer got the call: " .. tostring(r.error))
r = call(2, "asx:police:call", "911", "Again")
Test.assert(not r.ok and r.error == "wait a moment before calling again", "911 cooldown")
r = call(2, "asx:police:call", "backup")
Test.assert(not r.ok, "civilians cannot call backup")
r = call(1, "asx:police:call", "backup")
Test.assert(r.ok, "backup call")
Test.assertEq(Test.callServerExport("asx-police", "Alert", "robbery", 1.0, 2.0, 3.0, "Store alarm"), 1, "robbery alert from another resource")

-- MDT.
r = call(2, "asx:police:mdt:search", "Milo")
Test.assert(not r.ok, "civilians cannot use the MDT")
r = call(1, "asx:police:mdt:search", "Brandt")
Test.assert(r.ok and r.people[1] and r.people[1].citizenid == sus, "found by last name")
r = call(1, "asx:police:mdt:search", "Milo Bra")
Test.assert(r.ok and #r.people == 1, "found by full name")
r = call(1, "asx:police:mdt:search", "%' OR 1=1 --")
Test.assert(r.ok and #r.people == 0, "no injection: " .. tostring(r.error))
r = call(1, "asx:police:mdt:warrant", sus, "Failure to appear")
Test.assert(r.ok, "warrant: " .. tostring(r.error))
local warrant = r.id
r = call(1, "asx:police:mdt:warrant", "NOPE0000", "Whoever")
Test.assert(not r.ok, "no warrant for nobody")
r = call(1, "asx:police:mdt:report", "Traffic stop", "Stopped on Harbor Road, fined for speeding.", sus)
Test.assert(r.ok, "report: " .. tostring(r.error))
r = call(1, "asx:police:mdt:person", sus)
Test.assert(r.ok and r.person.name == "Milo Brandt" and #r.warrants == 1 and #r.reports == 1, "person file")
r = call(1, "asx:police:mdt:search", sus)
Test.assert(r.ok and r.people[1].warrants == 1, "warrant count in results")
r = call(1, "asx:police:mdt:clear", warrant)
Test.assert(r.ok, "warrant cleared")
r = call(1, "asx:police:mdt:clear", warrant)
Test.assert(not r.ok, "cleared once only")
r = call(1, "asx:police:mdt:reports")
Test.assert(r.ok and r.reports[1].title == "Traffic stop" and r.reports[1].subject == "Milo Brandt", "report list")
r = call(1, "asx:police:mdt:read", r.reports[1].id)
Test.assert(r.ok and r.report.body:find("speeding"), "report text")
r = call(1, "asx:police:mdt:plate", "ZZ999999")
Test.assert(not r.ok, "unknown plate")

-- Going off duty ends police powers.
core("SetDuty", 1, false)
Test.advanceTicks(2, 50)
r = call(1, "asx:police:mdt:reports")
Test.assert(not r.ok and r.error == "go on duty first", "off duty: no MDT")
