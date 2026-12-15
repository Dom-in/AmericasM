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

-- Company stash points: staff on duty open their company storage there; the server checks.
for job, spot in pairs(ASXSocietyConfig.stashes or {}) do
    if type(lib.target) == "table" and type(lib.target.addSphereZone) == "function" then
        lib.target.addSphereZone({
            coords = { x = spot.x, y = spot.y, z = spot.z }, radius = 1.5, distance = spot.reach, label = spot.label,
            prompt = "[E] " .. spot.label,
            options = { { name = "asx_stash_" .. job, label = spot.label, onSelect = function()
                CreateThread(function()
                    local r = lib.callback.await("asx:society:stash", job)
                    if type(r) == "table" and not r.ok then
                        lib.notify({ title = spot.label, description = r.error or "Try again", type = "error" })
                    end
                end)
            end } },
        })
    end
end
