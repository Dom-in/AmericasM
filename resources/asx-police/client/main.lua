-- Police commands, the cuffed state, dispatch pins and the MDT screen. Requests only: the server
-- picks the person (the nearest within reach) and checks every step.

local isOpen, cuffed = false, false
local pins = {}

local function say(res, good)
    if type(res) ~= "table" then
        lib.notify({ title = "Police", description = "No answer, try again", type = "error" })
    elseif res.ok then
        lib.notify({ title = "Police", description = good(res), type = "success" })
    else
        lib.notify({ title = "Police", description = res.error, type = "error" })
    end
end

local function request(name, good, ...)
    local args = table.pack(...)
    CreateThread(function()
        say(lib.callback.await(name, table.unpack(args, 1, args.n)), good)
    end)
end

RegisterCommand("cuff", function()
    request("asx:police:cuff", function(r) return (r.cuffed and "Cuffed " or "Uncuffed ") .. r.name end)
end, false)
RegisterCommand("escort", function()
    request("asx:police:escort", function(r) return r.escorting and ("Escorting " .. r.name) or "Let go" end)
end, false)
RegisterCommand("seat", function()
    request("asx:police:seat", function(r) return r.name .. " is in " .. r.plate end)
end, false)
RegisterCommand("unseat", function()
    request("asx:police:unseat", function(r) return r.name .. " is out of the car" end)
end, false)
RegisterCommand("search", function()
    request("asx:police:search", function(r) return "Searching " .. r.name end)
end, false)
RegisterCommand("fine", function(_, args)
    local amount = tonumber(args[1])
    local reason = table.concat(args, " ", 2)
    if amount == nil or reason == "" then
        lib.notify({ title = "Police", description = "Use /fine <amount> <reason>", type = "inform" })
        return
    end
    request("asx:police:fine", function(r) return ("Fined %s $%d"):format(r.name, r.amount) end, amount, reason)
end, false)
RegisterCommand("jail", function(_, args)
    local minutes = tonumber(args[1])
    if minutes == nil then
        lib.notify({ title = "Police", description = "Use /jail <minutes>", type = "inform" })
        return
    end
    request("asx:police:jail", function(r) return ("Jailed %s for %d min"):format(r.name, r.minutes) end, minutes)
end, false)
RegisterCommand("911", function(_, args)
    request("asx:police:call", function(r)
        return r.officers > 0 and "The police got your call" or "No officers are on duty right now"
    end, "911", table.concat(args, " "))
end, false)
RegisterCommand("backup", function()
    request("asx:police:call", function(r) return ("Backup call sent to %d officers"):format(r.officers) end, "backup")
end, false)

-- Cuffed: no running, jumping, fighting, weapons or cars. Checked every tick only while cuffed.
local BLOCKED = { 21, 22, 23, 24, 25, 37, 44, 45, 75, 140, 141, 142, 143, 257, 263, 264 }

RegisterNetEvent("asx:police:cuffed", function(on)
    if on == cuffed then
        return
    end
    cuffed = on == true
    if cuffed then
        pcall(PlayEmote, "mp_arresting", "idle", 49)
        CreateThread(function()
            while cuffed do
                for _, c in ipairs(BLOCKED) do
                    DisableControlAction(0, c, true)
                end
                Wait(0)
            end
        end)
        lib.notify({ title = "Police", description = "You are in cuffs", type = "inform" })
    else
        pcall(StopEmote)
        lib.notify({ title = "Police", description = "Cuffs off", type = "inform" })
    end
end)

RegisterNetEvent("asx:police:jail", function(secondsLeft)
    secondsLeft = tonumber(secondsLeft) or 0
    if secondsLeft > 0 then
        lib.notify({ title = "Jail", description = ("You are in jail for %d minutes"):format(math.max(1, math.ceil(secondsLeft / 60))), type = "inform" })
    else
        lib.notify({ title = "Jail", description = "You are free to go", type = "success" })
    end
end)

-- Dispatch: a notice and a map pin that goes away by itself.
RegisterNetEvent("asx:police:dispatch", function(c)
    if type(c) ~= "table" then
        return
    end
    local title = c.kind == "backup" and "Officer needs backup" or c.kind == "911" and "911 call" or ("Alert: " .. tostring(c.kind))
    lib.notify({ title = title, description = (c.from and (c.from .. ": ") or "") .. tostring(c.text), type = c.kind == "backup" and "error" or "inform" })
    if type(lib.blips) == "table" then
        local pin = lib.blips.add({ x = c.x, y = c.y, z = c.z, label = title })
        pins[#pins + 1] = pin
        SetTimeout((tonumber(c.pin) or 90) * 1000, function()
            pcall(function() pin:remove() end)
        end)
    end
end)

-- MDT screen (F9) ------------------------------------------------------------------------------

local function nui(action, data)
    SendNUIMessage({ action = action, data = data })
end

local function close()
    if isOpen then
        isOpen = false
        SetNuiFocus(false, false)
        nui("close")
    end
end

local function open()
    if isOpen or not ASX.IsPlayerLoaded() then
        return
    end
    CreateThread(function()
        local res = lib.callback.await("asx:police:mdt:open")
        if type(res) ~= "table" or not res.ok then
            lib.notify({ title = "MDT", description = type(res) == "table" and res.error or "Try again", type = "error" })
            return
        end
        isOpen = true
        nui("open", res)
        SetNuiFocus(true, true)
    end)
end

lib.addKeybind({ name = "asx_mdt", description = "Police MDT", defaultKey = "F9", onPressed = function()
    if isOpen then close() else open() end
end })
RegisterCommand("mdt", function() if isOpen then close() else open() end end, false)

-- Every screen request goes to the server; the answer goes back to the screen with its tag.
local MDT = {
    search = "asx:police:mdt:search", person = "asx:police:mdt:person", plate = "asx:police:mdt:plate",
    warrant = "asx:police:mdt:warrant", clear = "asx:police:mdt:clear", report = "asx:police:mdt:report",
    reports = "asx:police:mdt:reports", read = "asx:police:mdt:read", unjail = "asx:police:unjail",
}
RegisterNUICallback("mdt", function(d, cb)
    cb({})
    local name = type(d) == "table" and MDT[d.what]
    if not name then
        return
    end
    local args = type(d.args) == "table" and d.args or {}
    CreateThread(function()
        local res = lib.callback.await(name, args[1], args[2], args[3])
        nui("result", { what = d.what, tag = d.tag, res = type(res) == "table" and res or { ok = false, error = "no answer" } })
    end)
end)
RegisterNUICallback("close", function(_, cb) close(); cb({}) end)

local function reset()
    close()
    cuffed = false
    for _, pin in ipairs(pins) do
        pcall(function() pin:remove() end)
    end
    pins = {}
end
RegisterNetEvent("asx:playerLogout", reset)
AddEventHandler("onResourceStop", function(name)
    if name == GetCurrentResourceName() then
        reset()
    end
end)
