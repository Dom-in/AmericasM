-- Registration interface for a new character, then the first-spawn picker.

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

local function ask(name, ...)
    local args = table.pack(...)
    CreateThread(function()
        local res, err = lib.callback.await(name, table.unpack(args, 1, args.n))
        if type(res) ~= "table" then
            res = { ok = false, error = tostring(err or "no answer from the server") }
        end
        res.step = name
        nui("result", res)
    end)
end

AddEventHandler("asx:identity:open", function(slot)
    isOpen = true
    nui("open", { slot = slot })
    focus(true)
end)

RegisterNUICallback("submit", function(data, cb)
    if type(data) == "table" then
        ask("asx:identity:create", {
            firstname = data.firstname,
            lastname = data.lastname,
            dob = data.dob,
            sex = data.sex,
            height = tonumber(data.height),
            slot = tonumber(data.slot),
        })
    end
    cb({ ok = true })
end)

RegisterNUICallback("spawn", function(data, cb)
    ask("asx:identity:spawn", type(data) == "table" and data.id or nil)
    cb({ ok = true })
end)

RegisterNUICallback("cancel", function(_, cb)
    close()
    CreateThread(function()
        lib.callback.await("asx:identity:cancel")
        TriggerEvent("asx:multichar:reopen")
    end)
    cb({ ok = true })
end)

RegisterNetEvent("asx:playerLoaded", close)

AddEventHandler("onResourceStop", function(name)
    if name == GetCurrentResourceName() and isOpen then
        focus(false)
    end
end)
