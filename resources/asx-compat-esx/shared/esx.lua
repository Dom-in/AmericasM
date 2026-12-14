-- es_extended API surface on top of ASX. A resource written for it imports, in this order:
--   [imports] shared = ["@americasm-lib/init.lua", "@asx-core/imports.lua", "@asx-compat-esx/shared/esx.lua"]
-- with asx-core and asx-compat-esx in its dependencies. Then all three usual ways of getting the
-- object work: exports["es_extended"]:getSharedObject(), TriggerEvent("esx:getSharedObject", cb)
-- and the ESX global. Objects cannot cross resources, so ESX and xPlayer are built here, in the
-- importing resource; every call goes to asx-core through the asx-compat-esx forwarder.

if ESX ~= nil and ESX.__asx then
    return ESX
end

local IS_SERVER = type(RegisterServerCallback) == "function"
local RES = GetCurrentResourceName()

ESX = { __asx = true, PlayerData = {}, PlayerLoaded = false }

-- ESX names the cash account "money".
local TO_ASX = { money = "cash", cash = "cash", bank = "bank", black_money = "black_money" }
local FROM_ASX = { cash = "money", bank = "bank", black_money = "black_money" }
local LABELS = { money = "Cash", bank = "Bank", black_money = "Dirty Money" }

--- Calls an asx-core export through asx-compat-esx (which asx-core trusts).
local function call(name, ...)
    local r
    if RES == "asx-compat-esx" then
        r = ASXCompatForward(name, ...)
    else
        r = exports["asx-compat-esx"]:Call(name, ...)
    end
    if type(r) == "table" and type(r.ok) == "boolean" and (r.value ~= nil or r.error ~= nil or r.ok) then
        return r.ok, r.value
    end
    return r
end

--- Calls an asx-inventory export through asx-compat-esx; nil when asx-inventory is not running.
local function inv(name, ...)
    local r
    if RES == "asx-compat-esx" then
        r = ASXCompatInventory(name, ...)
    else
        r = exports["asx-compat-esx"]:Inv(name, ...)
    end
    if type(r) == "table" and type(r.ok) == "boolean" then
        return r.ok, r.error
    end
    return r
end

local function accountsList(accounts)
    local out = {}
    for _, a in ipairs({ "cash", "bank", "black_money" }) do
        local name = FROM_ASX[a]
        out[#out + 1] = { name = name, money = accounts and accounts[a] or 0, label = LABELS[name] }
    end
    return out
end

--- ESX-shaped player data from an ASX snapshot.
function ESX.ToPlayerData(d)
    if type(d) ~= "table" then
        return nil
    end
    return {
        source = d.source,
        identifier = d.identifier,
        citizenid = d.citizenid,
        name = d.name,
        firstName = d.firstname,
        lastName = d.lastname,
        dateofbirth = d.dob,
        sex = d.sex,
        height = d.height,
        money = d.accounts and d.accounts.cash or 0,
        accounts = accountsList(d.accounts),
        job = d.job,
        group = d.group,
        metadata = d.metadata or {},
        inventory = {},
        loadout = {},
    }
end

if IS_SERVER then
    local function newXPlayer(d)
        local src = d.source
        local x = { source = src, playerId = src, identifier = d.identifier, name = d.name, variables = {} }
        local function method(fn)
            return function(first, ...)
                if first == x then
                    return fn(...)
                end
                return fn(first, ...)
            end
        end
        local function fresh()
            return call("GetPlayerData", src) or d
        end
        local function account(name)
            local a = TO_ASX[name]
            if a == nil then
                return nil
            end
            return { name = FROM_ASX[a], money = call("GetMoney", src, a) or 0, label = LABELS[FROM_ASX[a]] }
        end
        x.getIdentifier = method(function() return d.identifier end)
        x.getName = method(function() return d.name end)
        x.getMoney = method(function() return call("GetMoney", src, "cash") or 0 end)
        x.addMoney = method(function(n, reason) return (call("AddMoney", src, "cash", n, reason)) end)
        x.removeMoney = method(function(n, reason) return (call("RemoveMoney", src, "cash", n, reason)) end)
        x.setMoney = method(function(n, reason) return (call("SetMoney", src, "cash", n, reason)) end)
        x.getAccount = method(account)
        x.getAccounts = method(function() return accountsList(fresh().accounts) end)
        x.addAccountMoney = method(function(a, n, reason) return TO_ASX[a] ~= nil and (call("AddMoney", src, TO_ASX[a], n, reason)) end)
        x.removeAccountMoney = method(function(a, n, reason) return TO_ASX[a] ~= nil and (call("RemoveMoney", src, TO_ASX[a], n, reason)) end)
        x.setAccountMoney = method(function(a, n, reason) return TO_ASX[a] ~= nil and (call("SetMoney", src, TO_ASX[a], n, reason)) end)
        x.getJob = method(function() return fresh().job end)
        x.setJob = method(function(job, grade) return (call("SetJob", src, job, tonumber(grade) or 0)) end)
        x.getGroup = method(function() return call("GetGroup", src) end)
        x.getMeta = method(function(key) return call("GetMetadata", src, key) end)
        x.setMeta = method(function(key, value) return (call("SetMetadata", src, key, value)) end)
        x.set = method(function(k, v) x.variables[k] = v end)
        x.get = method(function(k) return x.variables[k] end)
        x.getCoords = method(function(asVector)
            local px, py, pz = GetPlayerCoords(src)
            if asVector and type(vector3) == "function" then
                return vector3(px or 0.0, py or 0.0, pz or 0.0)
            end
            return { x = px, y = py, z = pz }
        end)
        x.triggerEvent = method(function(name, ...) TriggerClientEvent(name, src, ...) end)
        x.showNotification = method(function(msg) TriggerClientEvent("cta:lib:notify", src, tostring(msg)) end)
        x.kick = method(function(reason) DropPlayer(src, reason or "Kicked") end)
        -- Items live in the character's pockets in asx-inventory.
        local function pockets()
            return d.citizenid and ("player:" .. d.citizenid) or nil
        end
        local function itemLabel(item)
            local items = inv("GetItems")
            return type(items) == "table" and items[item] and items[item].label or item
        end
        x.getInventory = method(function(minimal)
            local snap = inv("GetInventory", pockets())
            local out = {}
            for _, s in ipairs(type(snap) == "table" and snap.slots or {}) do
                if minimal then
                    out[s.item] = (out[s.item] or 0) + s.count
                else
                    out[#out + 1] = { name = s.item, label = s.label, count = s.count, weight = s.weight, slot = s.slot, metadata = s.metadata }
                end
            end
            return out
        end)
        x.getInventoryItem = method(function(item)
            return { name = item, count = inv("GetItemCount", pockets(), item) or 0, label = itemLabel(item) }
        end)
        x.hasItem = method(function(item, n)
            local count = inv("GetItemCount", pockets(), item) or 0
            return count >= (tonumber(n) or 1), count
        end)
        x.canCarryItem = method(function(item, n) return inv("CanCarry", pockets(), item, tonumber(n) or 1) == true end)
        x.addInventoryItem = method(function(item, n, meta) return (inv("AddItem", pockets(), item, tonumber(n) or 1, meta)) == true end)
        x.removeInventoryItem = method(function(item, n) return (inv("RemoveItem", pockets(), item, tonumber(n) or 1)) == true end)
        x.getWeight = method(function()
            local snap = inv("GetInventory", pockets())
            return type(snap) == "table" and snap.weight or 0
        end)
        x.getMaxWeight = method(function()
            local snap = inv("GetInventory", pockets())
            return type(snap) == "table" and snap.maxWeight or 0
        end)
        x.getLoadout = method(function() return {} end)
        return x
    end

    function ESX.GetPlayerFromId(src)
        local d = call("GetPlayerData", tonumber(src))
        return d and newXPlayer(d) or nil
    end

    function ESX.GetPlayerFromIdentifier(identifier)
        local d = call("GetPlayerByIdentifier", identifier)
        return d and newXPlayer(d) or nil
    end

    function ESX.GetExtendedPlayers(key, value)
        local out = {}
        for i, d in ipairs(call("GetPlayers", key, value) or {}) do
            out[i] = newXPlayer(d)
        end
        return out
    end

    function ESX.GetPlayers()
        local out = {}
        for i, d in ipairs(call("GetPlayers") or {}) do
            out[i] = d.source
        end
        return out
    end

    function ESX.GetJobs()
        return call("GetJobs") or {}
    end

    function ESX.DoesJobExist(job, grade)
        local j = ESX.GetJobs()[job]
        if j == nil then
            return false
        end
        for _, g in ipairs(j.grades) do
            if g.grade == tonumber(grade) then
                return true
            end
        end
        return false
    end

    ESX.RegisterServerCallback = ASX.RegisterServerCallback
    ESX.RegisterCommand = ASX.RegisterCommand
    ESX.RegisterUsableItem = function(item, cb)
        return ASX.RegisterUsableItem(item, function(src, name, slot)
            cb(src, name, slot)
        end)
    end
    function ESX.Trace(msg)
        print("[" .. RES .. "] " .. tostring(msg))
    end

    -- Handlers of these events receive an xPlayer built here, not the plain data that travelled.
    local nativeAddEventHandler = AddEventHandler
    AddEventHandler = function(name, fn)
        if name == "esx:playerLoaded" and type(fn) == "function" then
            return nativeAddEventHandler(name, function(src, data, ...)
                fn(src, (type(data) == "table" and data.source) and newXPlayer(data) or ESX.GetPlayerFromId(src), ...)
            end)
        end
        return nativeAddEventHandler(name, fn)
    end
else
    function ESX.GetPlayerData()
        local d = ASX.GetPlayerData()
        if d then
            ESX.PlayerData = ESX.ToPlayerData(d)
        end
        return ESX.PlayerData
    end

    function ESX.IsPlayerLoaded()
        return ASX.IsPlayerLoaded()
    end

    function ESX.SetPlayerData(key, value)
        ESX.PlayerData[key] = value
    end

    ESX.TriggerServerCallback = ASX.TriggerServerCallback

    function ESX.ShowNotification(msg)
        if type(lib) == "table" and type(lib.notify) == "function" then
            lib.notify({ description = tostring(msg), type = "info" })
        end
    end

    RegisterNetEvent("esx:playerLoaded", function(data)
        ESX.PlayerData, ESX.PlayerLoaded = data or {}, true
    end)
    RegisterNetEvent("esx:onPlayerLogout", function()
        ESX.PlayerData, ESX.PlayerLoaded = {}, false
    end)
    RegisterNetEvent("esx:setJob", function(job)
        ESX.PlayerData.job = job
    end)
    RegisterNetEvent("esx:setAccountMoney", function(acc)
        for _, a in ipairs(ESX.PlayerData.accounts or {}) do
            if type(acc) == "table" and a.name == acc.name then
                a.money = acc.money
            end
        end
        if type(acc) == "table" and acc.name == "money" then
            ESX.PlayerData.money = acc.money
        end
    end)
end

-- getSharedObject: export alias and the legacy event form, both answered inside this VM.
local nativeExports = exports
local esxProxy = {}
esxProxy.getSharedObject = function()
    return ESX
end
exports = setmetatable({}, {
    __index = function(_, key)
        if key == "es_extended" then
            return esxProxy
        end
        return nativeExports[key]
    end,
    __call = function(_, ...)
        return nativeExports(...)
    end,
})

local nativeTriggerEvent = TriggerEvent
TriggerEvent = function(name, cb, ...)
    if name == "esx:getSharedObject" and type(cb) == "function" then
        cb(ESX)
        return
    end
    return nativeTriggerEvent(name, cb, ...)
end

return ESX
