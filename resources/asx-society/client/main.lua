-- Boss menu (F6, bosses only) and company notices. Requests only; the server decides.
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

local function open()
    if isOpen or not ASX.IsPlayerLoaded() then
        return
    end
    CreateThread(function()
        local res = lib.callback.await("asx:society:open")
        if type(res) ~= "table" or not res.ok then
            lib.notify({ title = "Company", description = type(res) == "table" and res.error or "Try again in a moment", type = "error" })
            return
        end
        isOpen = true
        nui("open", res)
        SetNuiFocus(true, true)
    end)
end

lib.addKeybind({ name = "asx_company", description = "Company (bosses)", defaultKey = "F6", onPressed = function()
    if isOpen then close() else open() end
end })

local function request(name, ...)
    local args = table.pack(...)
    CreateThread(function()
        local res = lib.callback.await(name, table.unpack(args, 1, args.n))
        nui("result", type(res) == "table" and res or { ok = false, error = "no answer" })
    end)
end

RegisterNUICallback("hire", function(d, cb) request("asx:society:hire", tonumber(d.target), tonumber(d.grade)); cb({}) end)
RegisterNUICallback("rank", function(d, cb) request("asx:society:rank", d.citizenid, tonumber(d.grade)); cb({}) end)
RegisterNUICallback("fire", function(d, cb) request("asx:society:fire", d.citizenid); cb({}) end)
RegisterNUICallback("wage", function(d, cb) request("asx:society:wage", tonumber(d.grade), tonumber(d.wage)); cb({}) end)
RegisterNUICallback("storage", function(_, cb)
    close()
    request("asx:society:storage")
    cb({})
end)
RegisterNUICallback("close", function(_, cb) close(); cb({}) end)

RegisterNetEvent("asx:society:notice", function(text)
    lib.notify({ title = "Work", description = tostring(text), type = "inform" })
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
    if what == "company" then
        open()
    elseif what == "close" and isOpen then
        close()
    end
end)
