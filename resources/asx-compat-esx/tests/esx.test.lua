-- es_extended surface on ASX: object access, xPlayer money/jobs/metadata, callbacks.
local function core(name, ...)
    return Test.callServerExport("asx-core", name, ...)
end

Test.advanceTicks(30, 50)
Test.connectPlayer(1, "Esx", "cta:00000000000000e1")
local created = core("CreateCharacter", 1, { firstname = "Erin", lastname = "Sx", dob = "1992-06-01", sex = "f", height = 165, slot = 1 })
Test.assert(created.ok == true, "character created: " .. tostring(created.error))
Test.assert(core("LoadCharacter", 1, created.value).ok == true, "character loaded")

local r = Test.callServerExport("asx-compat-esx", "SelfTest", 1)
Test.assert(r.ok == true, "esx self-test: " .. table.concat(r.failures or {}, "; "))
Test.assertEq(r.checks, 17, "every esx check ran")

-- Server callbacks keep the ESX shape: cb(source, respond, ...) with several return values.
local ok, payload = Test.awaitCallback(1, "asx-compat-esx:echo", "hello")
Test.assert(ok == true, "callback answered")
Test.assert(type(payload) == "table" and payload.__asxMulti == true, "multiple values travel together")
Test.assertEq(payload.values[1], "hello", "first value")
Test.assertEq(payload.values[2], 1, "second value is the source")

-- Untrusted resources cannot move money through asx-core directly; the forwarder is trusted.
Test.assertEq(Test.callServerExport("asx-compat-esx", "Call", "GetMoney", 1, "cash"), 520, "forwarded read")
Test.assert(Test.callServerExport("asx-compat-esx", "Call", "DeleteCharacter", 1, created.value) == nil, "unlisted calls are not forwarded")
