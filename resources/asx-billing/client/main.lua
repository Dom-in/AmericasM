-- Bills screen (F7) and the "you got a bill" notice. Requests only; the server decides.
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
        local res = lib.callback.await("asx:billing:list")
        if type(res) ~= "table" or not res.ok then
            lib.notify({ title = "Bills", description = type(res) == "table" and res.error or "Try again in a moment", type = "error" })
            return
        end
        isOpen = true
        nui("open", res)
        SetNuiFocus(true, true)
    end)
end

lib.addKeybind({ name = "asx_bills", description = "Bills", defaultKey = "F7", onPressed = function()
    if isOpen then close() else open() end
end })

local function request(name, ...)
    local args = table.pack(...)
    CreateThread(function()
        local res = lib.callback.await(name, table.unpack(args, 1, args.n))
        nui("result", type(res) == "table" and res or { ok = false, error = "no answer" })
    end)
end

RegisterNUICallback("send", function(d, cb) request("asx:billing:send", tonumber(d.target), tonumber(d.amount), d.label, d.company == true); cb({}) end)
RegisterNUICallback("pay", function(d, cb) request("asx:billing:pay", d.id, d.account); cb({}) end)
RegisterNUICallback("decline", function(d, cb) request("asx:billing:decline", d.id); cb({}) end)
RegisterNUICallback("cancel", function(d, cb) request("asx:billing:cancel", d.id); cb({}) end)
RegisterNUICallback("close", function(_, cb) close(); cb({}) end)

RegisterNetEvent("asx:billing:received", function(b)
    if type(b) ~= "table" then
        return
    end
    lib.notify({ title = "New bill", description = ("%s · $%s · %s. Press F7 to view."):format(tostring(b.from), tostring(b.amount), tostring(b.label)), type = "inform" })
end)

RegisterNetEvent("asx:billing:paid", function(b)
    lib.notify({ title = "Bill paid", description = ("Bill #%s was paid."):format(tostring(type(b) == "table" and b.id or "?")), type = "success" })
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
    if what == "bills" then
        open()
    elseif what == "close" and isOpen then
        close()
    end
end)
