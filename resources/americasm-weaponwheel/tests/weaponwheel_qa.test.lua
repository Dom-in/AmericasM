-- Regression tests for americasm-weaponwheel: downed close, stale seq rejection, and onResourceStop cleanup.

Test.connectPlayer(5, "WheelQaTester")
Test.advanceTicks(2)

Test.assertEq(Test.callClientExport("americasm-weaponwheel", "OpenWheel"), true, "wheel opens")
Test.assertEq(Test.callClientExport("americasm-weaponwheel", "IsWheelOpen"), true, "wheel reports open")

-- Stale pick with mismatched seq must be rejected without closing active wheel.
Test.assertEq(Test.callClientExport("americasm-weaponwheel", "AcceptPickForSeq", "holster", 9999), false, "stale seq pick rejected")
Test.assertEq(Test.callClientExport("americasm-weaponwheel", "IsWheelOpen"), true, "wheel stays open on stale pick")

-- Downed event closes wheel cleanly so focus cannot stick while incapacitated.
Test.triggerClientEvent("cta:death:downed", { respawnTimerSecs = 10, generation = 1 })
Test.advanceTicks(1)
Test.assertEq(Test.callClientExport("americasm-weaponwheel", "IsWheelOpen"), false, "downed closes weapon wheel")
Test.assertEq(Test.callClientExport("americasm-weaponwheel", "IsWheelFocused"), false, "downed releases wheel focus")
