-- Regression test for americasm-loadingscreen: rules prompt focus is released on decline and onResourceStop.

Test.connectPlayer(1, "RulesTester")
Test.advanceTicks(1)

Test.triggerClientEvent("americasm:rules:prompt", '{"version":1,"title":"Rules"}')
Test.advanceTicks(1)
Test.assertEq(Test.callClientExport("americasm-loadingscreen", "IsRulesFocusActive"), true, "rules prompt acquires focus")

Test.triggerClientEvent("americasm:rules:state", "declined", "user declined")
Test.advanceTicks(1)
Test.assertEq(Test.callClientExport("americasm-loadingscreen", "IsRulesFocusActive"), false, "declined state releases focus")

Test.triggerClientEvent("americasm:rules:prompt", '{"version":1,"title":"Rules"}')
Test.advanceTicks(1)
Test.assertEq(Test.callClientExport("americasm-loadingscreen", "IsRulesFocusActive"), true, "rules prompt re-acquires focus")
Test.triggerClientEvent("onResourceStop", "americasm-loadingscreen")
Test.advanceTicks(1)
Test.assertEq(Test.callClientExport("americasm-loadingscreen", "IsRulesFocusActive"), false, "onResourceStop releases rules focus")
