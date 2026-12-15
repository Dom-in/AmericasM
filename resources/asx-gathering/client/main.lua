-- Fishing and mining spots: E to work, a second option to sell. The server keeps the clock.
local busy = false

local function work(kind, label)
    if busy then
        return
    end
    busy = true
    CreateThread(function()
        local r = lib.callback.await("asx:gathering:start", kind)
        if type(r) ~= "table" or not r.ok then
            lib.notify({ title = label, description = type(r) == "table" and r.error or "Try again", type = "error" })
            busy = false
            return
        end
        lib.notify({ title = label, description = ("Working… %d seconds. Stay at the spot."):format(r.seconds), type = "inform" })
        Wait(r.seconds * 1000 + 600)
        local f = lib.callback.await("asx:gathering:finish")
        if type(f) == "table" and f.ok then
            lib.notify({ title = label, description = "You got: " .. f.label, type = "success" })
        else
            lib.notify({ title = label, description = type(f) == "table" and f.error or "Try again", type = "error" })
        end
        busy = false
    end)
end

local function sell(kind, label)
    CreateThread(function()
        local r = lib.callback.await("asx:gathering:sell", kind)
        if type(r) == "table" and r.ok then
            lib.notify({ title = label, description = ("Sold %d for $%d"):format(r.sold, r.earned), type = "success" })
        else
            lib.notify({ title = label, description = type(r) == "table" and r.error or "Try again", type = "error" })
        end
    end)
end

for kind, a in pairs(ASXGatheringConfig.activities) do
    for i, s in ipairs(a.spots) do
        if type(lib.blips) == "table" then
            lib.blips.add({ x = s.x, y = s.y, z = s.z, label = s.label })
        end
        if type(lib.target) == "table" and type(lib.target.addSphereZone) == "function" then
            lib.target.addSphereZone({
                coords = { x = s.x, y = s.y, z = s.z }, radius = 2.0, distance = ASXGatheringConfig.reach, label = s.label,
                drawMarker = true, prompt = "[E] " .. a.label,
                options = {
                    { name = ("asx_%s_%d"):format(kind, i), label = a.label, onSelect = function() work(kind, a.label) end },
                    { name = ("asx_%s_sell_%d"):format(kind, i), label = "Sell your " .. a.label:lower() .. " haul", onSelect = function() sell(kind, a.label) end },
                },
            })
        end
    end
end
