-- Repairs, cleaning and inspection of the nearest spawned car. Vehicle health and dirt natives
-- come with engine task T-018; until a server has them every action says it is not available.

local C = ASXMechanicConfig

local function fail(text)
    return { ok = false, error = text }
end

local function available()
    local n = ASX.native
    return {
        inspect = n("GetVehicleEngineHealth") ~= nil and n("GetVehicleBodyHealth") ~= nil,
        repair = n("SetVehicleFixed") ~= nil or (n("SetVehicleEngineHealth") ~= nil and n("SetVehicleBodyHealth") ~= nil),
        clean = n("SetVehicleDirtLevel") ~= nil,
        kit = n("GetVehicleEngineHealth") ~= nil and n("SetVehicleEngineHealth") ~= nil,
    }
end

local function isMechanic(src)
    local p = ASX.GetPlayerFromId(src)
    local job = p and p.getJob()
    return type(job) == "table" and C.jobs[job.name] == true and job.onduty == true
end

--- The nearest spawned car and the engine's handle for it.
local function nearestCar(src)
    local ok, car = pcall(function() return exports["asx-vehicles"]:NearestSpawned(src, C.reach) end)
    if not ok or type(car) ~= "table" or car.netId == nil then
        return nil
    end
    local fromNet = ASX.native("NetworkGetEntityFromNetworkId")
    return car, fromNet and fromNet(car.netId) or car.netId
end

local function call(name, ...)
    local f = ASX.native(name)
    if f == nil then
        return nil
    end
    local ok, r = pcall(f, ...)
    return ok and r or nil
end

local function status(veh)
    local engine, body = tonumber(call("GetVehicleEngineHealth", veh)), tonumber(call("GetVehicleBodyHealth", veh))
    return {
        engine = engine and math.floor(engine + 0.5) or nil,
        body = body and math.floor(body + 0.5) or nil,
        dirt = tonumber(call("GetVehicleDirtLevel", veh)),
    }
end

--- Runs a mechanic action on the nearest car: fn(src, car, veh) returns the reply.
local function act(name, need, fn)
    lib.callback.register(name, function(src)
        if not lib.throttle("asx:mechanic", src, 4, 2) then
            return fail("slow down")
        end
        if ASX.GetPlayerFromId(src) == nil then
            return fail("no character loaded")
        end
        if not available()[need] then
            return fail("this is not available on this server yet")
        end
        if not isMechanic(src) then
            return fail("only mechanics on duty can do that")
        end
        local car, veh = nearestCar(src)
        if car == nil then
            return fail("no car close enough")
        end
        return fn(src, car, veh)
    end)
end

act("asx:mechanic:inspect", "inspect", function(_, car, veh)
    local s = status(veh)
    s.ok, s.plate = true, car.plate
    return s
end)

act("asx:mechanic:repair", "repair", function(src, car, veh)
    local pockets = exports["asx-inventory"]:PlayerInventoryId(src)
    local took = pockets and exports["asx-inventory"]:RemoveItem(pockets, C.repairItem, 1)
    if type(took) ~= "table" or not took.ok then
        return fail("you need a repair kit")
    end
    if ASX.native("SetVehicleFixed") then
        call("SetVehicleFixed", veh)
    else
        call("SetVehicleEngineHealth", veh, 1000.0)
        call("SetVehicleBodyHealth", veh, 1000.0)
    end
    return { ok = true, plate = car.plate }
end)

act("asx:mechanic:clean", "clean", function(_, car, veh)
    call("SetVehicleDirtLevel", veh, 0.0)
    return { ok = true, plate = car.plate }
end)

-- A repair kit gets a broken engine running again, for anyone. The kit is used up before this
-- runs, so it goes back when there is nothing to fix or the server cannot do it.
ASX.RegisterUsableItem(C.repairItem, function(src)
    local pockets = exports["asx-inventory"]:PlayerInventoryId(src)
    local function giveBack(text)
        if pockets then
            exports["asx-inventory"]:AddItem(pockets, C.repairItem, 1)
        end
        lib.notify(text, src)
    end
    if not available().kit then
        return giveBack("Repair kits cannot be used on this server yet.")
    end
    local car, veh = nearestCar(src)
    if car == nil then
        return giveBack("Stand next to a car to use the repair kit.")
    end
    local engine = tonumber(call("GetVehicleEngineHealth", veh))
    if engine ~= nil and engine >= C.kitEngineHealth then
        return giveBack("The engine runs; a mechanic can do the rest.")
    end
    call("SetVehicleEngineHealth", veh, C.kitEngineHealth + 0.0)
    lib.notify("You patch up the engine.", src)
end)

exports("Available", available)
