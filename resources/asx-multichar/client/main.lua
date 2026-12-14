-- Character selection interface. Sends intents; the server decides.

local isOpen = false

local function nui(action, data)
    SendNUIMessage({ action = action, data = data or {} })
end

local function focus(on)
    SetNuiFocus(on, on)
    if type(SetNuiFocusKeepInput) == "function" then
        SetNuiFocusKeepInput(false)
    end
end

local function close()
    if isOpen then
        isOpen = false
        nui("close")
        focus(false)
    end
end

--- Asks the server for the character cards and shows the selector.
local function refresh()
    CreateThread(function()
        if ASX.IsPlayerLoaded() then
            return
        end
        local list, err
        -- A busy server says so (retry); try a few times before showing it.
        for attempt = 1, 4 do
            list, err = lib.callback.await("asx:multichar:list")
            if type(list) ~= "table" or not list.retry then
                break
            end
            Wait(400 * attempt)
        end
        if type(list) ~= "table" then
            list = { error = tostring(err or "no answer from the server") }
        end
        if list.error == nil and ASX.IsPlayerLoaded() then
            return
        end
        isOpen = true
        nui("open", list)
        focus(true)
    end)
end

local function act(name, ...)
    local args = table.pack(...)
    CreateThread(function()
        local res, err = lib.callback.await(name, table.unpack(args, 1, args.n))
        if type(res) ~= "table" then
            res = { ok = false, error = tostring(err or "no answer from the server") }
        end
        nui("result", res)
    end)
end

RegisterNUICallback("select", function(data, cb)
    act("asx:multichar:select", type(data) == "table" and data.citizenid or nil)
    cb({ ok = true })
end)

RegisterNUICallback("delete", function(data, cb)
    if type(data) == "table" then
        act("asx:multichar:delete", data.citizenid, data.name)
    end
    cb({ ok = true })
end)

RegisterNUICallback("create", function(data, cb)
    close()
    TriggerEvent("asx:identity:open", type(data) == "table" and tonumber(data.slot) or nil)
    cb({ ok = true })
end)

RegisterNetEvent("asx:multichar:open", refresh)
AddEventHandler("asx:multichar:reopen", refresh)
RegisterNetEvent("asx:playerLoaded", close)

AddEventHandler("onResourceStop", function(name)
    if name == GetCurrentResourceName() and isOpen then
        focus(false)
    end
end)

-- First open once this client is in the session.
CreateThread(function()
    while type(GetLocalPlayerServerId) == "function" and GetLocalPlayerServerId() == nil do
        Wait(500)
    end
    refresh()
end)
