-- Client-side V2 garage blips, 3D markers, [E] lib.target Flat Industrial NUI garage menu & notifications.

local cachedVehicles = {}
local garageBlips = {}
local garageZoneIds = {}
local pendingActions = {}

local function notifyGarage(msg, kind)
    if type(lib) == "table" and type(lib.notify) == "function" then
        lib.notify({ title = "Garage", description = tostring(msg), type = kind or "info" })
    elseif ShowNotification then
        ShowNotification(tostring(msg))
    end
end

local function openGarageMenu(garageId, garageLabel)
    if type(lib) ~= "table" or type(lib.registerContext) ~= "function" then
        return
    end
    local options = {}
    for i = 1, #cachedVehicles do
        local v = cachedVehicles[i]
        local status = v.stored and "Stored" or "Outside"
        local lockStr = v.locked and "Locked" or "Unlocked"
        options[#options + 1] = {
            title = string.format("%s [%s] — %s", tostring(v.model), tostring(v.plate), status),
            description = string.format("Garage: %s | %s", tostring(v.garageId), lockStr),
            onSelect = function()
                if pendingActions[v.plate] then
                    return
                end
                pendingActions[v.plate] = true
                if v.stored then
                    TriggerServerEvent("cta:garage:spawn", v.plate, garageId)
                else
                    TriggerServerEvent("cta:garage:store", v.plate, garageId)
                end
                if type(SetTimeout) == "function" then
                    local p = v.plate
                    pcall(SetTimeout, 1500, function()
                        pendingActions[p] = nil
                    end)
                else
                    pendingActions[v.plate] = nil
                end
            end,
        }
    end
    if #options == 0 then
        options[1] = {
            title = "No Personal Vehicles Stored",
            description = "Register or purchase a vehicle to access it here.",
            disabled = true,
        }
    end
    lib.registerContext({
        id = "americasm_garage_menu",
        title = tostring(garageLabel or "Personal Garage"),
        options = options,
    })
    lib.showContext("americasm_garage_menu")
end

local function registerGarageZones()
    if type(lib) ~= "table" or type(GarageConfig.garages) ~= "table" then
        return
    end
    for garageId, spot in pairs(GarageConfig.garages) do
        local label = tostring(spot.label or garageId)
        if type(lib.blips) == "table" and type(lib.blips.add) == "function" then
            garageBlips[#garageBlips + 1] = lib.blips.add({ x = spot.x, y = spot.y, z = spot.z, label = label })
        end
        if type(lib.target) == "table" and type(lib.target.addSphereZone) == "function" then
            local zid = lib.target.addSphereZone({
                coords = { x = spot.x, y = spot.y, z = spot.z },
                radius = 3.5,
                distance = 4.5,
                label = label,
                drawMarker = true,
                prompt = "[E] " .. label,
                options = {
                    {
                        name = "open_garage",
                        label = "Open " .. label,
                        onSelect = function()
                            openGarageMenu(garageId, label)
                        end,
                    },
                },
            })
            if zid ~= nil then
                garageZoneIds[#garageZoneIds + 1] = zid
            end
        end
    end
end

RegisterNetEvent("cta:garage:listUpdated", function(list)
    if type(list) == "table" then
        cachedVehicles = list
        pendingActions = {}
    end
end)

RegisterNetEvent("cta:garage:spawned", function(info)
    if type(info) == "table" then
        if info.plate then pendingActions[info.plate] = nil end
        notifyGarage("Spawned " .. tostring(info.model or "vehicle") .. " [" .. tostring(info.plate or "") .. "]", "success")
    end
end)

RegisterNetEvent("cta:garage:stored", function(info)
    if type(info) == "table" then
        if info.plate then pendingActions[info.plate] = nil end
        notifyGarage("Stored vehicle [" .. tostring(info.plate or "") .. "]", "info")
    end
end)

RegisterNetEvent("cta:garage:lockChanged", function(info)
    if type(info) == "table" then
        local state = (info.locked == true) and "LOCKED" or "UNLOCKED"
        notifyGarage("Vehicle [" .. tostring(info.plate or "") .. "] " .. state, info.locked and "warn" or "success")
    end
end)

exports("GetCachedGarageVehicles", function()
    return cachedVehicles
end)

AddEventHandler("onResourceStart", function(resName)
    if resName == "americasm-garage" then
        registerGarageZones()
        print("americasm-garage client v2 controller ready (blips, 3D markers, lib.target NUI)")
    end
end)

AddEventHandler("onResourceStop", function(resName)
    if resName == "americasm-garage" then
        pendingActions = {}
        for i = 1, #garageBlips do
            if garageBlips[i] and type(garageBlips[i].remove) == "function" then
                pcall(function() garageBlips[i]:remove() end)
            end
        end
        garageBlips = {}
        if type(lib) == "table" and type(lib.target) == "table" and type(lib.target.removeZone) == "function" then
            for i = 1, #garageZoneIds do
                pcall(lib.target.removeZone, garageZoneIds[i])
            end
        end
        garageZoneIds = {}
        if type(lib) == "table" and type(lib.getOpenContextMenu) == "function" and lib.getOpenContextMenu() == "americasm_garage_menu" then
            pcall(lib.hideContext, false)
        end
    end
end)
