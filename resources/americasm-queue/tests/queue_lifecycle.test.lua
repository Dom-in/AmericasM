-- Regression tests for americasm-queue: priority ordering, dequeue, and idle efficiency.

Test.connectPlayer(1, "QueueTester")
Test.advanceTicks(1)

local e1 = Test.callServerExport("americasm-queue", "Enqueue", "cta:q_user", "User", "default")
local e2 = Test.callServerExport("americasm-queue", "Enqueue", "cta:q_vip", "VIP", "vip")
local e3 = Test.callServerExport("americasm-queue", "Enqueue", "cta:q_owner", "Owner", "owner")
Test.assert(e1.ok and e2.ok and e3.ok, "all three enqueue")

Test.assertEq(Test.callServerExport("americasm-queue", "GetQueuePosition", "cta:q_owner"), 1, "owner is #1")
Test.assertEq(Test.callServerExport("americasm-queue", "GetQueuePosition", "cta:q_vip"), 2, "vip is #2")
Test.assertEq(Test.callServerExport("americasm-queue", "GetQueuePosition", "cta:q_user"), 3, "default is #3")

local admitted = Test.callServerExport("americasm-queue", "ProcessQueue", 2)
Test.assert(type(admitted) == "table" and #admitted == 2 and admitted[1] == "cta:q_owner" and admitted[2] == "cta:q_vip", "highest priority admitted first")

-- Clear remaining via ClearQueue / onResourceStop helper export.
Test.assertEq(Test.callServerExport("americasm-queue", "ClearQueueOnStop"), 1, "ClearQueueOnStop drains remaining queued entry")
Test.assertEq(#Test.callServerExport("americasm-queue", "GetQueueSnapshot"), 0, "queue empty after stop cleanup")
