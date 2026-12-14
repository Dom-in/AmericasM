-- lib.points, lib.timer and lib.addKeybind logic (runs the lib's SelfTest in the client VM).
local result = Test.callClientExport("americasm-lib", "SelfTest")
Test.assert(type(result) == "table", "SelfTest returned a table")
if not result.ok then
    error("lib SelfTest failed: " .. table.concat(result.failures or {}, "; "))
end
Test.assert((result.checks or 0) >= 25, "SelfTest ran its checks")
