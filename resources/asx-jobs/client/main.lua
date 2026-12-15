-- Route job commands (/deliveries, /trucking, /fares) and the next-stop marker. The server
-- checks every stop.
local shift, blip, dropping = nil, nil, false

local function clearBlip()
    if blip then
        blip:remove()
        blip = nil
    end
end

local function showStop(s)
    shift = s
    clearBlip()
    if s and type(lib.blips) == "table" then
        blip = lib.blips.add({ x = s.stop.x, y = s.stop.y, z = s.stop.z, label = s.label .. ": " .. s.stop.label })
    end
end

for kind, route in pairs(ASXJobsConfig.routes) do
    local tag = "asx:jobs:" .. kind
    RegisterCommand(route.command, function()
        CreateThread(function()
            if shift and shift.kind == kind then
                local res = lib.callback.await(tag .. ":stop")
                showStop(nil)
                lib.notify({ title = route.label, description = ("Shift over: %d stops, $%d earned."):format(res and res.drops or 0, res and res.earned or 0), type = "inform" })
                return
            end
            local res = lib.callback.await(tag .. ":start")
            if type(res) == "table" and res.ok then
                showStop(res.shift)
                lib.notify({ title = route.label, description = ("Go to %s for $%d. /%s again to stop."):format(res.shift.stop.label, res.shift.pay, route.command), type = "inform" })
            elseif type(res) == "table" then
                lib.notify({ title = route.label, description = res.error, type = "error" })
            end
        end)
    end, false)
end

-- Check twice a second whether the player reached the stop; the server confirms it.
CreateThread(function()
    while true do
        Wait(500)
        if shift and not dropping then
            local x, y, z = GetPlayerCoords()
            local s, route = shift.stop, ASXJobsConfig.routes[shift.kind]
            local r = math.min(4.0, route.reach)
            if tonumber(x) and (x - s.x) ^ 2 + (y - s.y) ^ 2 + (z - s.z) ^ 2 < r * r then
                dropping = true
                local res = lib.callback.await("asx:jobs:" .. shift.kind .. ":drop")
                if type(res) == "table" and res.ok then
                    showStop(res.shift)
                    lib.notify({ title = route.label, description = ("+$%d. Next: %s."):format(res.paid, res.shift.stop.label), type = "success" })
                elseif type(res) == "table" then
                    lib.notify({ title = route.label, description = res.error, type = "error" })
                    if res.error == "this stop could not be confirmed" or res.error == "start a shift first" or res.error == "go on duty first" then
                        showStop(nil)
                    end
                end
                Wait(1500)
                dropping = false
            end
        end
    end
end)

RegisterNetEvent("asx:playerLogout", function()
    showStop(nil)
end)
AddEventHandler("onResourceStop", function(name)
    if name == GetCurrentResourceName() then
        clearBlip()
    end
end)
