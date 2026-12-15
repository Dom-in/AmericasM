-- R08 regression test: bounded callback retention, consume/expiry/stop release,
-- duplicate/late reply rejection, and baseline recovery over thousands of calls.

-- 1. Basic trigger -> dual-VM server reply -> consume -> second poll nil.
local id1 = Test.callClientExport("americasm-lib", "TriggerCallback", "cta:lib:serverInfo")
Test.assert(type(id1) == "number" and id1 >= 1, "TriggerCallback must return positive reqId")

local res1 = Test.callClientExport("americasm-lib", "GetCallbackResult", id1)
Test.assert(type(res1) == "table" and res1.ok == true, "completed callback must return result")
Test.assert(type(res1.result) == "table" and res1.result.city ~= nil, "completed callback must preserve server payload")

local res1Again = Test.callClientExport("americasm-lib", "GetCallbackResult", id1)
Test.assert(res1Again == nil, "GetCallbackResult must release entry on consume")

-- 2. Duplicate reply for an already-consumed reqId and unsolicited reply for an unknown reqId must be ignored.
Test.triggerClientEvent("cta:lib:callbackResponse", id1, true, { tag = "dup-stale" })
Test.triggerClientEvent("cta:lib:callbackResponse", 999999, true, { tag = "unsolicited" })
Test.assert(
  Test.callClientExport("americasm-lib", "GetCallbackResult", id1) == nil,
  "duplicate reply must not re-populate consumed reqId"
)
Test.assert(
  Test.callClientExport("americasm-lib", "GetCallbackResult", 999999) == nil,
  "unsolicited reply must not populate completedResults"
)

-- 3. Thousands of lost + unconsumed callbacks remain strictly bounded.
local lostId = 0
for i = 1, 600 do
  lostId = Test.callClientExport("americasm-lib", "TriggerCallback", "cta:lib:lost", i)
end
for i = 1, 600 do
  local cid = Test.callClientExport("americasm-lib", "TriggerCallback", "cta:lib:unconsumed", i)
  Test.triggerClientEvent("cta:lib:callbackResponse", cid, true, i)
end

local statsBusy = Test.callClientExport("americasm-lib", "GetCallbackStats")
Test.assert(type(statsBusy) == "table", "GetCallbackStats must return a table")
Test.assert(
  statsBusy.pending <= 256,
  "pendingCallbacks must be bounded (<= 256), got " .. tostring(statsBusy.pending)
)
Test.assert(
  statsBusy.completed <= 256,
  "completedResults must be bounded (<= 256), got " .. tostring(statsBusy.completed)
)

-- 4. Expiry returns retained entries to baseline 0/0 and late replies after expiry are ignored.
Test.advanceTicks(25, 500)
local statsExpired = Test.callClientExport("americasm-lib", "GetCallbackStats")
Test.assertEq(statsExpired.pending, 0, "pendingCallbacks must expire back to 0")
Test.assertEq(statsExpired.completed, 0, "completedResults must expire back to 0")

Test.triggerClientEvent("cta:lib:callbackResponse", lostId, true, { stale = true })
local statsAfterLate = Test.callClientExport("americasm-lib", "GetCallbackStats")
Test.assertEq(statsAfterLate.completed, 0, "late reply after expiry must be ignored")
Test.assert(
  Test.callClientExport("americasm-lib", "GetCallbackResult", lostId) == nil,
  "late reply after expiry must not resolve"
)

-- 5. Resource stop releases both pending/completed entries and any held NUI focus immediately.
local pStop = Test.callClientExport("americasm-lib", "TriggerCallback", "cta:lib:stopPending")
local cStop = Test.callClientExport("americasm-lib", "TriggerCallback", "cta:lib:stopDone")
Test.triggerClientEvent("cta:lib:callbackResponse", cStop, true, "done")
Test.triggerClientEvent("americasm:lib:nui:focus", true, true, false)
Test.triggerClientEvent("onResourceStop", "americasm-lib")
local statsStopped = Test.callClientExport("americasm-lib", "GetCallbackStats")
Test.assertEq(statsStopped.pending, 0, "onResourceStop must clear pending callbacks")
Test.assertEq(statsStopped.completed, 0, "onResourceStop must clear completed results")
Test.assert(Test.callClientExport("americasm-lib", "GetCallbackResult", pStop) == nil)
Test.assert(Test.callClientExport("americasm-lib", "GetCallbackResult", cStop) == nil)
