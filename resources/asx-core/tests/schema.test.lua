-- The unified schema applies on the platform database and is idempotent.
Test.advanceTicks(30, 50)
local s = Test.callServerExport("asx-core", "SchemaState")
Test.assert(type(s) == "table", "schema state readable")
Test.assert(s.status == "ready", "schema ready, got " .. tostring(s.status) .. ": " .. tostring(s.error))
Test.assertEq(s.version, s.latest, "every migration applied")

-- The database refuses overdrafts, orphans and invalid states, and cascades character deletes.
Test.assert(Test.callServerExport("asx-core", "SchemaSelfTest") == true, "self-test starts")
Test.advanceTicks(40, 50)
local r = Test.callServerExport("asx-core", "SchemaSelfTestResult")
Test.assert(type(r) == "table", "self-test finished")
Test.assert(r.ok == true, "schema self-test: " .. table.concat(r.failures or {}, "; "))
Test.assertEq(r.checks, 10, "every schema check ran")
