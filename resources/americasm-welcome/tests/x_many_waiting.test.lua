-- A full server: over a thousand players waiting for their card must stay inside the tick budget
-- (the harness fails any tick over it), and the cards still show.

for pid = 1, 1200 do
    Test.connectPlayer(pid, "Player " .. pid)
end
Test.advanceTicks(200, 40)
Test.assert(Test.callClientExport("americasm-welcome", "IsOpen") == true, "cards still show on a full server")
