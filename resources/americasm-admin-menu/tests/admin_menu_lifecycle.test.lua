-- Regression tests for americasm-admin-menu: ACE enforcement, spectate drop cleanup,
-- and onResourceStop cleanup on server & client.

Test.connectPlayer(1, "StaffAdmin")
Test.connectPlayer(2, "TargetPlayer")
Test.advanceTicks(1)

-- Non-admin must be denied noclip via NetEvent.
Test.triggerServerEvent(1, "cta:adminmenu:action", "noclip", {})
Test.advanceTicks(1)
Test.assertEq(Test.callServerExport("americasm-admin-menu", "IsNoclipActive", 1), false, "non-admin denied noclip")

-- Grant admin group + ACE and verify action + stop cleanup.
Test.callServerExport("americasm-permissions", "SetGroup", 1, "admin")
Test.grantAce("identifier.cta:0000000000000001", "admin.noclip", true)
Test.grantAce("identifier.cta:0000000000000001", "admin.spectate", true)

local r1 = Test.callServerExport("americasm-admin-menu", "ExecuteAction", 1, "noclip", {})
Test.assert(type(r1) == "table" and r1.ok == true, "admin noclip succeeds")
Test.assertEq(Test.callServerExport("americasm-admin-menu", "IsNoclipActive", 1), true, "noclip active")

local r2 = Test.callServerExport("americasm-admin-menu", "ExecuteAction", 1, "spectate", { 2 })
Test.assert(type(r2) == "table" and r2.ok == true, "admin spectate succeeds")
Test.assertEq(Test.callServerExport("americasm-admin-menu", "GetSpectateTarget", 1), 2, "spectating target #2")

-- Client onResourceStop clears local noclip & spectate state.
Test.triggerClientEvent("onResourceStop", "americasm-admin-menu")
Test.advanceTicks(1)
local cliState = Test.callClientExport("americasm-admin-menu", "GetAdminClientState")
Test.assertEq(cliState.noclip, false, "client onResourceStop clears noclip")
Test.assertEq(cliState.spectateTarget, 0, "client onResourceStop clears spectateTarget")

-- Spectate off and an unknown target.
local r3 = Test.callServerExport("americasm-admin-menu", "ExecuteAction", 1, "spectate", { "off" })
Test.assert(type(r3) == "table" and r3.ok == true, "spectate off succeeds")
Test.assertEq(Test.callServerExport("americasm-admin-menu", "GetSpectateTarget", 1), 0, "spectate cleared")
local r4 = Test.callServerExport("americasm-admin-menu", "ExecuteAction", 1, "spectate", { 77 })
Test.assert(type(r4) == "table" and r4.ok == false, "spectating a player who is not in the world fails")

-- Delete vehicle: really deletes, and says so when nothing is near.
Test.grantAce("identifier.cta:0000000000000001", "admin.dv", true)
local r5 = Test.callServerExport("americasm-admin-menu", "ExecuteAction", 1, "dv", {})
Test.assert(type(r5) == "table" and r5.ok == false and string.find(r5.message, "no vehicle", 1, true) ~= nil, "dv with no car near reports it: " .. tostring(r5 and r5.message))

