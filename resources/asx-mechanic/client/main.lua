-- /repair, /clean and /inspect for mechanics. Requests only; the server decides.

local function run(name, done)
    CreateThread(function()
        local r = lib.callback.await("asx:mechanic:" .. name)
        if type(r) == "table" and r.ok then
            lib.notify({ title = "Mechanic", description = done(r), type = "success" })
        else
            lib.notify({ title = "Mechanic", description = type(r) == "table" and r.error or "Try again", type = "error" })
        end
    end)
end

local function pct(v, max)
    return v and ("%d%%"):format(math.floor(v / max * 100 + 0.5)) or "?"
end

RegisterCommand("repair", function()
    run("repair", function(r) return "Repaired " .. r.plate end)
end, false)
RegisterCommand("clean", function()
    run("clean", function(r) return "Cleaned " .. r.plate end)
end, false)
RegisterCommand("inspect", function()
    run("inspect", function(r)
        return ("%s · engine %s · body %s · dirt %s"):format(r.plate, pct(r.engine, 1000), pct(r.body, 1000), r.dirt and pct(r.dirt, 15) or "?")
    end)
end, false)
