-- Building entrances and the homes screen. Requests only; the server decides.
local isOpen, building = false, nil

local function nui(action, data)
    SendNUIMessage({ action = action, data = data })
end

local function close()
    if not isOpen then
        return
    end
    isOpen, building = false, nil
    SetNuiFocus(false, false)
    nui("close")
end

local function open(bid)
    if isOpen or not ASX.IsPlayerLoaded() then
        return
    end
    CreateThread(function()
        local res = lib.callback.await("asx:housing:open", bid)
        if type(res) ~= "table" or not res.ok then
            lib.notify({ title = "Homes", description = type(res) == "table" and res.error or "Try again in a moment", type = "error" })
            return
        end
        isOpen, building = true, bid
        nui("open", res)
        SetNuiFocus(true, true)
    end)
end

for bid, b in pairs(ASXHousingConfig.buildings) do
    if type(lib.blips) == "table" then
        lib.blips.add({ x = b.x, y = b.y, z = b.z, label = b.label })
    end
    if type(lib.target) == "table" and type(lib.target.addSphereZone) == "function" then
        lib.target.addSphereZone({
            coords = { x = b.x, y = b.y, z = b.z }, radius = 1.5, distance = ASXHousingConfig.reach, label = b.label,
            drawMarker = true, prompt = "[E] " .. b.label,
            options = { { name = "asx_home_" .. bid, label = "Homes", onSelect = function() open(bid) end } },
        })
    end
end

local function request(name, ...)
    local args = table.pack(...)
    CreateThread(function()
        local res = building and lib.callback.await(name, building, table.unpack(args, 1, args.n))
        nui("result", type(res) == "table" and res or { ok = false, error = "no answer" })
    end)
end

RegisterNUICallback("buy", function(d, cb) request("asx:housing:buy", d.id, d.account); cb({}) end)
RegisterNUICallback("sell", function(d, cb) request("asx:housing:sell", d.id); cb({}) end)
RegisterNUICallback("givekey", function(d, cb) request("asx:housing:givekey", d.id, tonumber(d.target)); cb({}) end)
RegisterNUICallback("takekeys", function(d, cb) request("asx:housing:takekeys", d.id); cb({}) end)
RegisterNUICallback("storage", function(d, cb)
    local bid = building
    close()
    CreateThread(function()
        local res = lib.callback.await("asx:housing:storage", bid, d.id)
        if type(res) == "table" and not res.ok then
            lib.notify({ title = "Storage", description = res.error, type = "error" })
        end
    end)
    cb({})
end)
RegisterNUICallback("enter", function(d, cb)
    local bid = building
    close()
    CreateThread(function()
        local res = lib.callback.await("asx:housing:enter", bid, d.id)
        if type(res) == "table" and res.ok then
            lib.notify({ title = res.home, description = "You are inside. /outfits for the wardrobe, /leave to go out.", type = "inform" })
        else
            lib.notify({ title = "Home", description = type(res) == "table" and res.error or "Try again", type = "error" })
        end
    end)
    cb({})
end)
RegisterNUICallback("close", function(_, cb) close(); cb({}) end)

RegisterCommand("leave", function()
    CreateThread(function()
        local res = lib.callback.await("asx:housing:leave")
        lib.notify({ title = "Home", description = type(res) == "table" and res.ok and "You went outside." or "You are not inside a home.", type = "inform" })
    end)
end, false)

-- /outfits lists the wardrobe; /outfit save|wear|delete <name>. Inside a home only.
local function wardrobeSay(res, good)
    if type(res) == "table" and res.ok then
        lib.notify({ title = "Wardrobe", description = good(res), type = "success" })
    else
        lib.notify({ title = "Wardrobe", description = type(res) == "table" and res.error or "Try again", type = "error" })
    end
end
local function list(res)
    return #res.outfits > 0 and ("Outfits: " .. table.concat(res.outfits, ", ")) or "The wardrobe is empty."
end
RegisterCommand("outfits", function()
    CreateThread(function() wardrobeSay(lib.callback.await("asx:housing:outfits"), list) end)
end, false)
RegisterCommand("outfit", function(_, args)
    local verb, name = args[1], table.concat(args, " ", 2)
    local cb = ({ save = "asx:housing:outfit:save", wear = "asx:housing:outfit:wear", delete = "asx:housing:outfit:delete" })[verb or ""]
    if cb == nil or name == "" then
        lib.notify({ title = "Wardrobe", description = "Use /outfit save|wear|delete <name>", type = "inform" })
        return
    end
    CreateThread(function()
        wardrobeSay(lib.callback.await(cb, name), function(res) return res.wearing and ("Wearing " .. res.wearing) or list(res) end)
    end)
end, false)

RegisterNetEvent("asx:housing:notice", function(text)
    lib.notify({ title = "Home", description = tostring(text), type = "inform" })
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
    if what == "homes" then
        open(arg)
    elseif what == "close" and isOpen then
        close()
    end
end)
