-- /deliveries and the delivery route marker. The server checks every drop.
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
        blip = lib.blips.add({ x = s.stop.x, y = s.stop.y, z = s.stop.z, label = "Delivery: " .. s.stop.label })
    end
end

RegisterCommand("deliveries", function()
    CreateThread(function()
        if shift then
            local res = lib.callback.await("asx:jobs:delivery:stop")
            showStop(nil)
            lib.notify({ title = "Deliveries", description = ("Shift over: %d drops, $%d earned."):format(res and res.drops or 0, res and res.earned or 0), type = "inform" })
            return
        end
        local res = lib.callback.await("asx:jobs:delivery:start")
        if type(res) == "table" and res.ok then
            showStop(res.shift)
            lib.notify({ title = "Deliveries", description = ("Take this load to %s. $%d per drop. /deliveries again to stop."):format(res.shift.stop.label, res.shift.pay), type = "inform" })
        elseif type(res) == "table" then
            lib.notify({ title = "Deliveries", description = res.error, type = "error" })
        end
    end)
end, false)

-- Check twice a second whether the player reached the stop; the server confirms it.
CreateThread(function()
    while true do
        Wait(500)
        if shift and not dropping then
            local x, y, z = GetPlayerCoords()
            local s = shift.stop
            if tonumber(x) and (x - s.x) ^ 2 + (y - s.y) ^ 2 + (z - s.z) ^ 2 < 16 then
                dropping = true
                local res = lib.callback.await("asx:jobs:delivery:drop")
                if type(res) == "table" and res.ok then
                    showStop(res.shift)
                    lib.notify({ title = "Delivered", description = ("+$%d. Next: %s."):format(res.shift.pay, res.shift.stop.label), type = "success" })
                elseif type(res) == "table" then
                    lib.notify({ title = "Deliveries", description = res.error, type = "error" })
                    if res.error == "this delivery could not be confirmed" or res.error == "start a delivery shift first" then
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
