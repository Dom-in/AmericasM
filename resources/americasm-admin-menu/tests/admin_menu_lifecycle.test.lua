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
