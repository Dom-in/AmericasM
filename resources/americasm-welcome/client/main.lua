-- Welcome card NUI bridge: the server decides when to show it; closing it marks it seen.

local open = false
local focusOwned = false

local function otherNuiOwnsFocus()
    if focusOwned then
        return false
    end
    if type(IsNuiFocused) == "function" then
        local ok, focused = pcall(IsNuiFocused)
        if ok and focused == true then
            return true
        end
    end
    return false
end

local function resourceRunning(name)
    if name == nil then
        return true
    end
    if type(GetResourceState) == "function" then
        local ok, state = pcall(GetResourceState, name)
        if ok and type(state) == "string" then
            return state == "started"
        end
    end
    return true
end

local function setOpen(value, payload, forceRelease)
    local wantOpen = value == true
    if wantOpen and otherNuiOwnsFocus() then
        return false
    end
    open = wantOpen
    if type(SendNUIMessage) == "function" then
        pcall(SendNUIMessage, { action = open and "open" or "close", content = payload })
    end
    if type(SetNuiFocus) == "function" then
        if open then
            local okF, focused = pcall(SetNuiFocus, true, true)
            if not okF or focused == false then
                open = false
                focusOwned = false
                return false
            end
            focusOwned = true
        elseif focusOwned or forceRelease == true then
            focusOwned = false
            pcall(SetNuiFocus, false, false)
        end
    else
        focusOwned = open
    end
    return open
end

RegisterNetEvent("americasm:welcome:show", function(content)
    if type(content) ~= "table" then
        return
    end
    local keys = {}
    if type(content.keys) == "table" then
        for _, k in ipairs(content.keys) do
            if type(k) == "table" and resourceRunning(k.resource) then
                keys[#keys + 1] = { key = tostring(k.key or ""), label = tostring(k.label or "") }
            end
        end
    end
    setOpen(true, {
        title = tostring(content.title or ""),
        message = tostring(content.message or ""),
        rules = type(content.rules) == "table" and content.rules or {},
        link = tostring(content.link or ""),
        keys = keys,
    })
end)

-- Tell the server this client can show the card now (see the server's ready handler).
AddEventHandler("onClientResourceStart", function(resName)
    if resName == "americasm-welcome" then
        TriggerServerEvent("americasm:welcome:ready")
    end
end)

RegisterCommand("welcome", function()
    TriggerServerEvent("americasm:welcome:request")
end)

if type(RegisterNUICallback) == "function" then
    RegisterNUICallback("dismiss", function(_data, cb)
        setOpen(false)
        TriggerServerEvent("americasm:welcome:seen")
        if type(cb) == "function" then
            cb({ ok = true })
        end
    end)
end

AddEventHandler("onResourceStop", function(resName)
    if resName == "americasm-welcome" then
        setOpen(false, nil, true)
    end
end)

exports("IsOpen", function()
    return open
end)
