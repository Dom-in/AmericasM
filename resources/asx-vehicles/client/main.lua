-- Dealership screen and the lock key (L). Requests only; the server decides.
local isOpen = false

local function nui(action, data)
    SendNUIMessage({ action = action, data = data })
end

local function close()
    if not isOpen then
        return
    end
    isOpen = false
    SetNuiFocus(false, false)
    nui("close")
end

local function openDealer()
    if isOpen or not ASX.IsPlayerLoaded() then
        return
    end
    CreateThread(function()
        local res = lib.callback.await("asx:vehicles:dealer")
        if type(res) ~= "table" or not res.ok then
            lib.notify({ title = ASXDealerConfig.label, description = type(res) == "table" and res.error or "Try again in a moment", type = "error" })
            return
        end
        isOpen = true
        nui("open", res)
        SetNuiFocus(true, true)
    end)
end

local D = ASXDealerConfig
if type(lib.blips) == "table" then
    lib.blips.add({ x = D.x, y = D.y, z = D.z, label = D.label })
end
if type(lib.target) == "table" and type(lib.target.addSphereZone) == "function" then
    lib.target.addSphereZone({
        coords = { x = D.x, y = D.y, z = D.z }, radius = 1.5, distance = D.reach, label = D.label,
        drawMarker = true, prompt = "[E] Browse vehicles",
        options = { { name = "asx_dealer", label = "Browse vehicles", onSelect = openDealer } },
    })
end

lib.addKeybind({ name = "asx_vehicle_lock", description = "Lock or unlock your vehicle", defaultKey = "L", onPressed = function()
    if not ASX.IsPlayerLoaded() then
        return
    end
    CreateThread(function()
        local res = lib.callback.await("asx:vehicles:lock")
        if type(res) == "table" and res.ok then
            lib.notify({ title = res.plate, description = res.locked and "Locked" or "Unlocked", type = res.locked and "inform" or "success" })
        elseif type(res) == "table" then
            lib.notify({ title = "Vehicle", description = res.error, type = "error" })
        end
    end)
end })

RegisterNUICallback("buy", function(d, cb)
    CreateThread(function()
        local res = lib.callback.await("asx:vehicles:buy", d.model, d.account)
        nui("result", type(res) == "table" and res or { ok = false, error = "no answer" })
    end)
    cb({})
end)
RegisterNUICallback("close", function(_, cb) close(); cb({}) end)

RegisterNetEvent("asx:vehicles:notice", function(text)
    lib.notify({ title = "Vehicle", description = tostring(text), type = "inform" })
end)
RegisterNetEvent("asx:playerLogout", close)
AddEventHandler("onResourceStop", function(name)
    if name == GetCurrentResourceName() and isOpen then
        SetNuiFocus(false, false)
    end
end)

-- Local event used by the in-game check (asx-livecheck) to open or close this screen without key
-- presses. The server cannot send it, and every action on the screen is still checked server-side.
AddEventHandler("asx:dev:screen", function(what, arg)
    if what == "dealer" then
        openDealer()
    elseif what == "close" and isOpen then
        close()
    end
end)
