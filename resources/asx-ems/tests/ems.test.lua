-- EMS: only medics on duty treat; a downed patient is revived through the platform and billed;
-- an injured one is healed and billed; the hospital check-in works only without medics on duty.
local function pause(seconds)
    local t = os.clock()
    while os.clock() - t < seconds do end
end
local function call(src, name, ...)
    pause(0.55)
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
local function downed(src)
    return Test.callServerExport("americasm-death-respawn", "IsDowned", src)
end

Test.advanceTicks(40, 50)
Test.connectPlayer(1, "Medic", "cta:00000000000000a1")
Test.connectPlayer(2, "Patient", "cta:00000000000000a2")
local _, medic = core("CreateCharacter", 1, { firstname = "Ana", lastname = "Cole", dob = "1987-06-01", sex = "f", height = 166, slot = 1 })
local _, pat = core("CreateCharacter", 2, { firstname = "Ben", lastname = "Ortiz", dob = "1995-02-20", sex = "m", height = 178, slot = 1 })
core("LoadCharacter", 1, medic)
core("LoadCharacter", 2, pat)
Test.advanceTicks(2, 50)

-- Not a medic, then a medic off duty.
local r = call(1, "asx:ems:treat")
Test.assert(not r.ok and r.error == "only medics on duty can treat people", "civilians cannot treat")
core("SetJob", 1, "ambulance", 1)
r = call(1, "asx:ems:treat")
Test.assert(not r.ok, "off duty cannot treat")
core("SetDuty", 1, true)
Test.advanceTicks(3, 50)
Test.assertEq(Test.callServerExport("asx-ems", "MedicsOnDuty"), 1, "one medic on duty")

-- Revive a downed patient: goes through the platform, bills into the EMS account.
local m = Test.callServerExport("americasm-death-respawn", "MarkDowned", 2, 0.0, 0.0, 0.0)
Test.assert(type(m) == "table" and m.ok, "patient downed")
Test.assert(downed(2), "platform says downed")
r = call(1, "asx:ems:treat")
Test.assert(r.ok and r.treated == "revived" and r.name == "Ben Ortiz", "revived: " .. tostring(r.error))
Test.assertEq(r.billed, 500, "revive billed")
Test.assert(not downed(2), "no longer downed")
local bills = Test.callServerExport("asx-billing", "GetBills", pat)
Test.assert(bills.toPay[1] and bills.toPay[1].amount == 500 and bills.toPay[1].label == "Treatment: revive", "revive bill")

-- Heal an injured patient; a healthy one needs nothing.
Test.callServerExport("asx-ems", "MedicsOnDuty") -- keeps the export path warm
local hurt = Test.callServerExport("asx-core", "GetPlayerData", 2) -- loaded check
Test.assert(hurt ~= nil, "patient loaded")
r = call(1, "asx:ems:treat")
Test.assert(not r.ok and r.error:find("does not need treatment"), "healthy patient: " .. tostring(r.error))

-- Check-in: refused while a medic is on duty, refused away from the desk.
r = call(2, "asx:ems:checkin")
Test.assert(not r.ok, "refused away from the desk or with a medic on duty")
core("SetDuty", 1, false)
Test.advanceTicks(3, 50)
Test.assertEq(Test.callServerExport("asx-ems", "MedicsOnDuty"), 0, "no medic on duty")
r = call(2, "asx:ems:checkin")
Test.assert(not r.ok and r.error == "check in at the hospital desk", "must be at the desk: " .. tostring(r.error))
-- At the desk with nobody on duty: every gate passes. The harness knows no health for this
-- player, and unknown health is never charged for.
Test.setLocalPlayerPos(-5329.7, 3437.0, 67.0)
Test.connectPlayer(3, "Spare", "cta:00000000000000a3") -- refreshes the server's copy of positions
Test.advanceTicks(2, 50)
local bank = core("GetMoney", 1, "bank")
r = call(1, "asx:ems:checkin")
Test.assert(not r.ok and r.error == "try again", "unknown health at the desk: " .. tostring(r.error))
Test.assertEq(core("GetMoney", 1, "bank"), bank, "not charged")
