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

local function accountsList(accounts, minimal)
    if minimal then
        return {
            money = accounts and accounts.cash or 0,
            bank = accounts and accounts.bank or 0,
            black_money = accounts and accounts.black_money or 0,
        }
    end
    local out = {}
    for _, a in ipairs({ "cash", "bank", "black_money" }) do
        local name = FROM_ASX[a]
        out[#out + 1] = { name = name, money = accounts and accounts[a] or 0, label = LABELS[name] }
    end
    return out
end

local function finiteInt(v, minVal)
    local n = tonumber(v)
    if n == nil or n ~= n or n == math.huge or n == -math.huge then
        return nil
    end
    n = math.tointeger(n)
    if n == nil or (minVal ~= nil and n < minVal) then
        return nil
    end
    return n
end

local function finiteNum(v)
    local n = tonumber(v)
    if n == nil or n ~= n or n == math.huge or n == -math.huge then
        return nil
    end
    return n
end

-- Shared utility namespaces (ESX.Math, ESX.Table, ESX.DumpTable, ESX.GetRandomString).
ESX.Math = {}

function ESX.Math.Round(value, numDecimalPlaces)
    local n = finiteNum(value)
    if n == nil then
        return nil
    end
    local places = finiteInt(numDecimalPlaces, 0)
    if places and places > 0 then
        local mult = 10 ^ places
        return math.floor(n * mult + 0.5) / mult
    end
    return math.floor(n + 0.5)
end

function ESX.Math.GroupDigits(value)
    local n = finiteNum(value)
    if n == nil then
        return tostring(value)
    end
    local s = tostring(n)
    local sign = ""
    if s:sub(1, 1) == "-" then
        sign = "-"
        s = s:sub(2)
    end
    local dot = s:find(".", 1, true)
    local intPart = dot and s:sub(1, dot - 1) or s
    local fracPart = dot and s:sub(dot) or ""
    local out = {}
    local len = #intPart
    for i = 1, len do
        if i > 1 and (len - i + 1) % 3 == 0 then
            out[#out + 1] = ","
        end
        out[#out + 1] = intPart:sub(i, i)
    end
    return sign .. table.concat(out) .. fracPart
end

function ESX.Math.Trim(value)
    if type(value) ~= "string" then
        return nil
    end
    return (value:gsub("^%s+", ""):gsub("%s+$", ""))
end

ESX.Table = {}

function ESX.Table.SizeOf(t)
    if type(t) ~= "table" then
        return 0
    end
    local count = 0
    for _ in pairs(t) do
        count = count + 1
    end
    return count
end

function ESX.Table.Set(t)
    local set = {}
    if type(t) == "table" then
        for _, v in ipairs(t) do
            set[v] = true
        end
    end
    return set
end

function ESX.Table.IndexOf(t, value)
    if type(t) == "table" then
        for i = 1, #t do
            if t[i] == value then
                return i
            end
        end
    end
    return -1
end

function ESX.Table.LastIndexOf(t, value)
    if type(t) == "table" then
        for i = #t, 1, -1 do
            if t[i] == value then
                return i
            end
        end
    end
    return -1
end

function ESX.Table.Find(t, cb)
    if type(t) == "table" and type(cb) == "function" then
        for i = 1, #t do
            if cb(t[i]) then
                return t[i]
            end
        end
    end
    return nil
end

function ESX.Table.FindIndex(t, cb)
    if type(t) == "table" and type(cb) == "function" then
        for i = 1, #t do
            if cb(t[i]) then
                return i
            end
        end
    end
    return -1
end

function ESX.Table.Filter(t, cb)
    local out = {}
    if type(t) == "table" and type(cb) == "function" then
        for i = 1, #t do
            if cb(t[i]) then
                out[#out + 1] = t[i]
            end
        end
    end
    return out
end

function ESX.Table.Map(t, cb)
    local out = {}
    if type(t) == "table" and type(cb) == "function" then
        for i = 1, #t do
            out[i] = cb(t[i], i)
        end
    end
    return out
end

function ESX.Table.Reverse(t)
    local out = {}
    if type(t) == "table" then
        for i = #t, 1, -1 do
            out[#out + 1] = t[i]
        end
    end
    return out
end

local function cloneTable(t, seen)
    if type(t) ~= "table" then
        return t
    end
    seen = seen or {}
    if seen[t] then
        return seen[t]
    end
    local copy = {}
    seen[t] = copy
    for k, v in pairs(t) do
        copy[cloneTable(k, seen)] = cloneTable(v, seen)
    end
    return copy
end

function ESX.Table.Clone(t)
    return cloneTable(t)
end

function ESX.Table.Concat(t1, t2)
    local out = cloneTable(type(t1) == "table" and t1 or {})
    if type(t2) == "table" then
        for i = 1, #t2 do
            out[#out + 1] = t2[i]
        end
    end
    return out
end

function ESX.Table.Join(t, sep)
    if type(t) ~= "table" then
        return ""
    end
    local parts = {}
    for i = 1, #t do
        parts[i] = tostring(t[i])
    end
    return table.concat(parts, sep or ",")
end

function ESX.Table.Sort(t, order)
    local keys = {}
    if type(t) == "table" then
        for k in pairs(t) do
            keys[#keys + 1] = k
        end
    end
    if type(order) == "function" then
        table.sort(keys, function(a, b) return order(t, a, b) end)
    else
        table.sort(keys)
    end
    local i = 0
    return function()
        i = i + 1
        if keys[i] ~= nil then
            return keys[i], t[keys[i]]
        end
    end
end

local RAND_CHARS = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789"

function ESX.GetRandomString(length)
    local n = finiteInt(length, 1)
    if n == nil then
        return ""
    end
    n = math.min(n, 256)
    local out = {}
    for i = 1, n do
        local idx = math.random(1, #RAND_CHARS)
        out[i] = RAND_CHARS:sub(idx, idx)
    end
    return table.concat(out)
end

local function dumpValue(v, indent, seen)
    if type(v) ~= "table" then
        return tostring(v)
    end
    if seen[v] then
        return "<cycle>"
    end
    seen[v] = true
    local pad = string.rep("    ", indent)
    local out = { "{\n" }
    for k, val in pairs(v) do
        local key = type(k) == "number" and tostring(k) or ('"' .. tostring(k) .. '"')
        out[#out + 1] = pad .. "    [" .. key .. "] = " .. dumpValue(val, indent + 1, seen) .. ",\n"
    end
    out[#out + 1] = pad .. "}"
    return table.concat(out)
end

function ESX.DumpTable(tbl, nb)
    if type(tbl) ~= "table" then
        return tostring(tbl)
    end
    return dumpValue(tbl, finiteInt(nb, 0) or 0, {})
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
    local itemDefs
    --- The item definitions of asx-inventory, read once.
    function ESX.Items()
        if itemDefs == nil then
            local items = inv("GetItems")
            if type(items) ~= "table" then
                return {}
            end
            itemDefs = items
        end
        return itemDefs
    end

    function ESX.GetItemLabel(item)
        local def = type(item) == "string" and ESX.Items()[item] or nil
        return def and def.label or nil
    end

    function ESX.GetWeaponList(byHash)
        local items = ESX.Items()
        local names = {}
        for k, def in pairs(items) do
            if type(def) == "table" and def.weapon ~= nil then
                names[#names + 1] = k
            end
        end
        table.sort(names)
        if byHash then
            local out = {}
            for _, k in ipairs(names) do
                local def = items[k]
                out[def.weapon] = { name = k:upper(), label = def.label, hash = def.weapon, ammo = def.ammo }
            end
            return out
        end
        local out = {}
        for i, k in ipairs(names) do
            local def = items[k]
            out[i] = { name = k:upper(), label = def.label, hash = def.weapon, ammo = def.ammo }
        end
        return out
    end

    function ESX.GetWeapon(weaponName)
        if type(weaponName) ~= "string" then
            return nil
        end
        local want = weaponName:upper()
        for i, w in ipairs(ESX.GetWeaponList()) do
            if w.name == want then
                return i, w
            end
        end
        return nil
    end

    function ESX.GetWeaponLabel(weaponName)
        local _, w = ESX.GetWeapon(weaponName)
        return w and w.label or nil
    end

    function ESX.GetWeaponFromHash(weaponHash)
        local h = finiteInt(weaponHash)
        if h == nil then
            return nil
        end
        return ESX.GetWeaponList(true)[h]
    end

    local function newXPlayer(d)
        local src = d.source
        local x = {
            source = src,
            playerId = src,
            identifier = d.identifier,
            name = d.name,
            variables = {
                firstName = d.firstname,
                lastName = d.lastname,
                dateofbirth = d.dob,
                sex = d.sex,
                height = d.height,
            },
        }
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
        x.getName = method(function() return x.name end)
        x.getMoney = method(function() return call("GetMoney", src, "cash") or 0 end)
        x.addMoney = method(function(n, reason)
            local amt = finiteInt(n, 1)
            return amt ~= nil and (call("AddMoney", src, "cash", amt, reason)) == true
        end)
        x.removeMoney = method(function(n, reason)
            local amt = finiteInt(n, 1)
            return amt ~= nil and (call("RemoveMoney", src, "cash", amt, reason)) == true
        end)
        x.setMoney = method(function(n, reason)
            local amt = finiteInt(n, 0)
            return amt ~= nil and (call("SetMoney", src, "cash", amt, reason)) == true
        end)
        x.getAccount = method(account)
        x.getAccounts = method(function(minimal) return accountsList(fresh().accounts, minimal == true) end)
        x.addAccountMoney = method(function(a, n, reason)
            local amt = finiteInt(n, 1)
            return TO_ASX[a] ~= nil and amt ~= nil and (call("AddMoney", src, TO_ASX[a], amt, reason)) == true
        end)
        x.removeAccountMoney = method(function(a, n, reason)
            local amt = finiteInt(n, 1)
            return TO_ASX[a] ~= nil and amt ~= nil and (call("RemoveMoney", src, TO_ASX[a], amt, reason)) == true
        end)
        x.setAccountMoney = method(function(a, n, reason)
            local amt = finiteInt(n, 0)
            return TO_ASX[a] ~= nil and amt ~= nil and (call("SetMoney", src, TO_ASX[a], amt, reason)) == true
        end)
        x.getJob = method(function() return fresh().job end)
        x.setJob = method(function(job, grade)
            if type(job) ~= "string" then
                return false
            end
            local g = grade == nil and 0 or finiteInt(grade, 0)
            if g == nil then
                return false
            end
            return (call("SetJob", src, job, g)) == true
        end)
        x.getGroup = method(function() return call("GetGroup", src) end)
        x.getPlayTime = method(function() return fresh().playtime or 0 end)
        x.getMeta = method(function(key, subIndex)
            local val = call("GetMetadata", src, key)
            if subIndex == nil or type(val) ~= "table" then
                return val
            end
            if type(subIndex) == "table" then
                local out = {}
                for _, k in ipairs(subIndex) do
                    out[k] = val[k]
                end
                return out
            end
            return val[subIndex]
        end)
        x.setMeta = method(function(key, value, ...)
            if select("#", ...) >= 1 then
                local subValue = ...
                if type(key) ~= "string" or type(value) ~= "string" then
                    return false
                end
                local cur = call("GetMetadata", src, key)
                local tbl = type(cur) == "table" and cloneTable(cur) or {}
                tbl[value] = subValue
                return (call("SetMetadata", src, key, tbl))
            end
            return (call("SetMetadata", src, key, value))
        end)
        x.clearMeta = method(function(key, subValues)
            if type(key) ~= "string" then
                return false
            end
            if subValues == nil then
                return (call("SetMetadata", src, key, nil))
            end
            local cur = call("GetMetadata", src, key)
            if type(cur) ~= "table" then
                return false
            end
            local tbl = cloneTable(cur)
            if type(subValues) == "table" then
                for _, k in ipairs(subValues) do
                    tbl[k] = nil
                end
            else
                tbl[subValues] = nil
            end
            return (call("SetMetadata", src, key, tbl))
        end)
        x.set = method(function(k, v) x.variables[k] = v end)
        x.get = method(function(k) return x.variables[k] end)
        x.getCoords = method(function(asVector)
            local px, py, pz = GetPlayerCoords(src)
            if asVector and type(vector3) == "function" then
                return vector3(px or 0.0, py or 0.0, pz or 0.0)
            end
            return { x = px, y = py, z = pz }
        end)
        x.updateCoords = method(function()
            local px, py, pz = GetPlayerCoords(src)
            x.coords = { x = px, y = py, z = pz }
            return x.coords
        end)
        x.triggerEvent = method(function(name, ...) TriggerClientEvent(name, src, ...) end)
        x.showNotification = method(function(msg) TriggerClientEvent("cta:lib:notify", src, tostring(msg)) end)
        x.showHelpNotification = method(function(msg) TriggerClientEvent("cta:lib:notify", src, tostring(msg)) end)
        x.showAdvancedNotification = method(function(sender, subject, msg)
            local parts = {}
            if type(sender) == "string" and #sender > 0 then parts[#parts + 1] = sender end
            if type(subject) == "string" and #subject > 0 then parts[#parts + 1] = subject end
            if msg ~= nil then parts[#parts + 1] = tostring(msg) end
            TriggerClientEvent("cta:lib:notify", src, table.concat(parts, " - "))
        end)
        x.kick = method(function(reason) DropPlayer(src, reason or "Kicked") end)
        x.setCoords = method(function(c)
            if type(c) ~= "table" then
                return false
            end
            local cx, cy, cz = finiteNum(c.x), finiteNum(c.y), finiteNum(c.z)
            if cx == nil or cy == nil or cz == nil then
                return false
            end
            local h = c.heading or c.w
            if h ~= nil and finiteNum(h) == nil then
                return false
            end
            return SetPlayerCoords(src, cx, cy, cz, h and finiteNum(h) or nil) == true
        end)
        -- Like es_extended: the display name of this xPlayer only, not the character's name.
        x.setName = method(function(name)
            if type(name) == "string" and #name > 0 then
                x.name = name
            end
        end)
        -- Items live in the character's pockets in asx-inventory.
        local function pockets()
            return d.citizenid and ("player:" .. d.citizenid) or nil
        end
        local function itemLabel(item)
            return ESX.GetItemLabel(item) or item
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
            if type(item) ~= "string" then
                return nil
            end
            return { name = item, count = inv("GetItemCount", pockets(), item) or 0, label = itemLabel(item) }
        end)
        x.hasItem = method(function(item, n)
            if type(item) ~= "string" then
                return false, 0
            end
            local count = inv("GetItemCount", pockets(), item) or 0
            local need = n == nil and 1 or finiteInt(n, 1)
            if need == nil then
                return false, count
            end
            return count >= need, count
        end)
        x.canCarryItem = method(function(item, n)
            local qty = finiteInt(n, 1)
            return type(item) == "string" and qty ~= nil and inv("CanCarry", pockets(), item, qty) == true
        end)
        x.addInventoryItem = method(function(item, n, meta)
            local qty = finiteInt(n, 1)
            return type(item) == "string" and qty ~= nil and (inv("AddItem", pockets(), item, qty, meta)) == true
        end)
        x.removeInventoryItem = method(function(item, n)
            local qty = finiteInt(n, 1)
            return type(item) == "string" and qty ~= nil and (inv("RemoveItem", pockets(), item, qty)) == true
        end)
        x.setInventoryItem = method(function(item, n)
            local target = finiteInt(n, 0)
            if type(item) ~= "string" or target == nil or ESX.Items()[item] == nil then
                return false
            end
            local cur = inv("GetItemCount", pockets(), item)
            if type(cur) ~= "number" then
                return false
            end
            if target > cur then
                return (inv("AddItem", pockets(), item, target - cur)) == true
            elseif target < cur then
                return (inv("RemoveItem", pockets(), item, cur - target)) == true
            end
            return true
        end)
        x.canSwapItem = method(function(firstItem, firstCount, testItem, testCount)
            local n1, n2 = finiteInt(firstCount, 1), finiteInt(testCount, 1)
            local items = ESX.Items()
            local def1 = type(firstItem) == "string" and items[firstItem] or nil
            local def2 = type(testItem) == "string" and items[testItem] or nil
            if n1 == nil or n2 == nil or def1 == nil or def2 == nil then
                return false
            end
            local have = inv("GetItemCount", pockets(), firstItem) or 0
            if have < n1 then
                return false
            end
            local snap = inv("GetInventory", pockets())
            if type(snap) ~= "table" then
                return false
            end
            local newWeight = (snap.weight or 0) - (def1.weight or 0) * n1 + (def2.weight or 0) * n2
            return newWeight <= (snap.maxWeight or 0)
        end)
        x.getWeight = method(function()
            local snap = inv("GetInventory", pockets())
            return type(snap) == "table" and snap.weight or 0
        end)
        x.getMaxWeight = method(function()
            local snap = inv("GetInventory", pockets())
            return type(snap) == "table" and snap.maxWeight or 0
        end)
        -- Weapons are items (weapon_pistol); their rounds are the item named by the weapon's
        -- `ammo`. ESX names weapons WEAPON_PISTOL.
        local function weaponItem(name)
            local item = type(name) == "string" and name:lower() or nil
            local def = item and ESX.Items()[item]
            if def and def.weapon then
                return item, def
            end
        end
        local function loadout(minimal)
            local items, out, seen = ESX.Items(), {}, {}
            for _, s in ipairs((inv("GetInventory", pockets()) or {}).slots or {}) do
                local def = items[s.item]
                if def and def.weapon and not seen[s.item] then
                    seen[s.item] = true
                    local ammo = def.ammo and (inv("GetItemCount", pockets(), def.ammo) or 0) or 0
                    if minimal then
                        out[s.item:upper()] = { ammo = ammo }
                    else
                        out[#out + 1] = { name = s.item:upper(), label = def.label, ammo = ammo, components = {}, tintIndex = 0 }
                    end
                end
            end
            return out
        end
        x.getLoadout = method(loadout)
        x.hasWeapon = method(function(name)
            local item = weaponItem(name)
            return item ~= nil and (inv("GetItemCount", pockets(), item) or 0) > 0
        end)
        x.getWeapon = method(function(name)
            local want = type(name) == "string" and name:upper() or ""
            for i, w in ipairs(loadout(false)) do
                if w.name == want then
                    return i, w
                end
            end
        end)
        x.addWeapon = method(function(name, ammo)
            local item, def = weaponItem(name)
            if item == nil or inv("AddItem", pockets(), item, 1) ~= true then
                return false
            end
            ammo = finiteInt(ammo, 1) or 0
            if ammo > 0 and def.ammo then
                inv("AddItem", pockets(), def.ammo, ammo)
            end
            return true
        end)
        x.removeWeapon = method(function(name)
            local item = weaponItem(name)
            return item ~= nil and inv("RemoveItem", pockets(), item, 1) == true
        end)
        x.addWeaponAmmo = method(function(name, n)
            local _, def = weaponItem(name)
            n = finiteInt(n, 1)
            return def ~= nil and def.ammo ~= nil and n ~= nil and inv("AddItem", pockets(), def.ammo, n) == true
        end)
        x.removeWeaponAmmo = method(function(name, n)
            local _, def = weaponItem(name)
            n = finiteInt(n, 1)
            return def ~= nil and def.ammo ~= nil and n ~= nil and inv("RemoveItem", pockets(), def.ammo, n) == true
        end)
        x.setWeaponAmmo = method(function(name, n)
            local _, def = weaponItem(name)
            local target = finiteInt(n, 0)
            if def == nil or def.ammo == nil or target == nil then
                return false
            end
            local cur = inv("GetItemCount", pockets(), def.ammo)
            if type(cur) ~= "number" then
                return false
            end
            if target > cur then
                return inv("AddItem", pockets(), def.ammo, target - cur) == true
            elseif target < cur then
                return inv("RemoveItem", pockets(), def.ammo, cur - target) == true
            end
            return true
        end)
        return x
    end

    function ESX.SavePlayer(xPlayer, cb)
        local ok = call("SavePlayer", type(xPlayer) == "table" and xPlayer.source or xPlayer)
        if type(cb) == "function" then
            cb(ok == true)
        end
        return ok == true
    end

    function ESX.SavePlayers(cb)
        local ok = call("SavePlayers")
        if type(cb) == "function" then
            cb(ok == true)
        end
        return ok == true
    end

    function ESX.GetPlayerFromId(src)
        local pid = finiteInt(src, 1)
        if pid == nil then
            return nil
        end
        local d = call("GetPlayerData", pid)
        return d and newXPlayer(d) or nil
    end

    function ESX.GetPlayerFromIdentifier(identifier)
        if type(identifier) ~= "string" then
            return nil
        end
        local d = call("GetPlayerByIdentifier", identifier)
        return d and newXPlayer(d) or nil
    end

    function ESX.GetIdentifier(src)
        local pid = finiteInt(src, 1)
        if pid == nil then
            return nil
        end
        local d = call("GetPlayerData", pid)
        if type(d) == "table" and type(d.identifier) == "string" then
            return d.identifier
        end
        if type(GetPlayerIdentifier) == "function" then
            local ok, id = pcall(GetPlayerIdentifier, pid)
            if ok and type(id) == "string" and id ~= "" then
                return id
            end
        end
        return nil
    end

    function ESX.GetExtendedPlayers(key, value)
        local out = {}
        for i, d in ipairs(call("GetPlayers", key, value) or {}) do
            out[i] = newXPlayer(d)
        end
        return out
    end

    function ESX.GetNumPlayers(key, value)
        return #(call("GetPlayers", key, value) or {})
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
        local j = type(job) == "string" and ESX.GetJobs()[job] or nil
        local gNum = finiteInt(grade, 0)
        if j == nil or gNum == nil then
            return false
        end
        for _, g in ipairs(j.grades) do
            if g.grade == gNum then
                return true
            end
        end
        return false
    end

    function ESX.UseItem(src, item, ...)
        local pid = finiteInt(src, 1)
        if pid == nil or type(item) ~= "string" then
            return false
        end
        return call("UseItem", pid, item, ...) == true
    end

    local timeoutSeq, activeTimeouts = 0, {}

    function ESX.SetTimeout(msec, cb)
        local ms = finiteNum(msec)
        if ms == nil or ms < 0 or type(cb) ~= "function" then
            return nil
        end
        timeoutSeq = timeoutSeq + 1
        local id = timeoutSeq
        activeTimeouts[id] = true
        CreateThread(function()
            Wait(math.floor(ms))
            if activeTimeouts[id] then
                activeTimeouts[id] = nil
                cb()
            end
        end)
        return id
    end

    function ESX.ClearTimeout(id)
        if finiteInt(id, 1) ~= nil then
            activeTimeouts[id] = nil
        end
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
