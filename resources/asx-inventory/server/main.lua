-- Containers live in memory once read. A change is planned from memory under the container locks,
-- written in one transaction, and applied to memory only after the commit. Players can only move
-- items between their own pockets and containers the server opened for them.

local containers = {} -- [invId] = { id, kind, label, owner, maxSlots, maxWeight, slots = { [n] = { item, count, metadata } } }
local locks = {}
local openFor = {} -- [src] = invId of the container the server opened for that player
local KINDS = { player = true, stash = true, trunk = true, glovebox = true, drop = true, society = true, property = true }

local function log(msg)
    print("[asx-inventory] " .. msg)
end

local function trusted()
    local invoker = type(GetInvokingResource) == "function" and GetInvokingResource() or nil
    if invoker == nil or invoker == GetCurrentResourceName() or invoker:sub(1, 4) == "asx-" then
        return true
    end
    for _, name in ipairs(ASXConfig.trustedResources or {}) do
        if name == invoker then
            return true
        end
    end
    return false
end

local function validInvId(id)
    return type(id) == "string" and #id >= 3 and #id <= 64 and id:find("^[%w_:%-%.]+$") ~= nil
end

local function validCount(n, hi)
    n = math.tointeger(tonumber(n))
    if n == nil or n < 1 or n > (hi or 1000000) then
        return nil
    end
    return n
end

local function encodeMeta(meta)
    if meta == nil then
        return nil
    end
    if type(meta) ~= "table" then
        return false
    end
    local text = ASXJson.encode(meta)
    if text == nil or #text > ASXInventoryConfig.maxMetadataBytes then
        return false
    end
    return text
end

-- Locks ------------------------------------------------------------------------------------------

local function withLocks(ids, fn)
    local keys, seen = {}, {}
    for _, id in ipairs(ids) do
        if not seen[id] then
            seen[id] = true
            keys[#keys + 1] = id
        end
    end
    for _, k in ipairs(keys) do
        if locks[k] then
            return false, "busy"
        end
    end
    for _, k in ipairs(keys) do
        locks[k] = true
    end
    local res = table.pack(pcall(fn))
    for _, k in ipairs(keys) do
        locks[k] = nil
    end
    if not res[1] then
        local err = tostring(res[2])
        if err:find("CreateThread", 1, true) or err:find("DB calls per tick", 1, true) then
            return false, "busy"
        end
        log("operation failed: " .. err)
        return false, "internal error"
    end
    return table.unpack(res, 2, res.n)
end

-- Loading ----------------------------------------------------------------------------------------

local function load(id)
    local c = containers[id]
    if c then
        return c
    end
    local row = MySQL.single.await("SELECT inv_id, kind, label, owner, max_slots, max_weight FROM asx_stashes WHERE inv_id = ?", { id })
    if row == nil then
        return nil
    end
    c = {
        id = id, kind = row.kind, label = row.label, owner = row.owner,
        maxSlots = math.tointeger(row.max_slots), maxWeight = math.tointeger(row.max_weight), slots = {},
    }
    for _, r in ipairs(MySQL.query.await("SELECT slot, item, count, metadata FROM asx_inventory WHERE inv_id = ?", { id }) or {}) do
        local meta = r.metadata and ASXJson.decode(r.metadata) or nil
        c.slots[math.tointeger(r.slot)] = { item = r.item, count = math.tointeger(r.count), metadata = type(meta) == "table" and meta or nil }
    end
    containers[id] = c
    return c
end

local function weightOf(c)
    local w = 0
    for _, s in pairs(c.slots) do
        local def = ASXItems[s.item]
        w = w + (def and def.weight or 0) * s.count
    end
    return w
end

-- Planning: a plan maps slot -> new contents (false = empty) for one container ---------------------

local function current(c, plan, slot)
    local p = plan[slot]
    if p == nil then
        return c.slots[slot]
    end
    return p or nil
end

local function planWeight(c, plan)
    local w = weightOf(c)
    for slot, p in pairs(plan) do
        local old = c.slots[slot]
        if old then
            w = w - (ASXItems[old.item] and ASXItems[old.item].weight or 0) * old.count
        end
        if p then
            w = w + (ASXItems[p.item] and ASXItems[p.item].weight or 0) * p.count
        end
    end
    return w
end

--- Adds count of item to the plan: tops up matching stacks first, then fills empty slots.
local function planAdd(c, plan, item, count, meta)
    local def = ASXItems[item]
    if def == nil then
        return false, "unknown item"
    end
    local left = count
    if meta == nil and def.stack > 1 then
        for slot = 1, c.maxSlots do
            local s = current(c, plan, slot)
            if left > 0 and s and s.item == item and s.metadata == nil and s.count < def.stack then
                local take = math.min(left, def.stack - s.count)
                plan[slot] = { item = item, count = s.count + take }
                left = left - take
            end
        end
    end
    for slot = 1, c.maxSlots do
        if left > 0 and current(c, plan, slot) == nil then
            local take = math.min(left, def.stack)
            plan[slot] = { item = item, count = take, metadata = meta }
            left = left - take
        end
    end
    if left > 0 then
        return false, "not enough space"
    end
    if planWeight(c, plan) > c.maxWeight then
        return false, "too heavy"
    end
    return true
end

--- Removes count of item, last slots first so the hotbar keeps its items longest.
local function planRemove(c, plan, item, count)
    local left = count
    for slot = c.maxSlots, 1, -1 do
        local s = current(c, plan, slot)
        if left > 0 and s and s.item == item then
            local take = math.min(left, s.count)
            plan[slot] = s.count > take and { item = item, count = s.count - take, metadata = s.metadata } or false
            left = left - take
        end
    end
    if left > 0 then
        return false, "not enough items"
    end
    return true
end

--- SQL steps that store a plan.
local function planSteps(c, plan, steps)
    steps = steps or {}
    for slot, p in pairs(plan) do
        if p then
            -- NULL is written in the SQL, not passed as nil: parameter tables with holes lose
            -- entries, at the end of a table and when they cross to another resource.
            local meta = encodeMeta(p.metadata)
            steps[#steps + 1] = {
                query = ("INSERT INTO asx_inventory (inv_id, slot, item, count, metadata) VALUES (?, ?, ?, ?, %s) ON DUPLICATE KEY UPDATE item = VALUES(item), count = VALUES(count), metadata = VALUES(metadata)"):format(meta and "?" or "NULL"),
                values = { c.id, slot, p.item, p.count, meta },
            }
        else
            steps[#steps + 1] = { query = "DELETE FROM asx_inventory WHERE inv_id = ? AND slot = ?", values = { c.id, slot } }
        end
    end
    return steps
end

local function playerOf(id)
    local cid = id:match("^player:(.+)$")
    return cid and ASX.GetPlayerFromCitizenId(cid) or nil
end

local function snapshot(c)
    local slots = {}
    for slot, s in pairs(c.slots) do
        local def = ASXItems[s.item] or {}
        slots[#slots + 1] = {
            slot = slot, item = s.item, count = s.count, metadata = s.metadata,
            label = def.label or s.item, weight = def.weight or 0, stack = def.stack or 1,
            usable = ASX.core("IsItemUsable", s.item) == true or def.consume == true,
        }
    end
    return { id = c.id, kind = c.kind, label = c.label, maxSlots = c.maxSlots, maxWeight = c.maxWeight, weight = weightOf(c), slots = slots }
end

local function push(c)
    local xPlayer = playerOf(c.id)
    if xPlayer then
        TriggerClientEvent("asx:inventory:update", xPlayer.source, snapshot(c))
    end
    for src, openId in pairs(openFor) do
        if openId == c.id then
            TriggerClientEvent("asx:inventory:update", src, snapshot(c))
        end
    end
end

local function apply(c, plan)
    for slot, p in pairs(plan) do
        c.slots[slot] = p or nil
    end
end

--- Writes the plans of one or two containers in one transaction, then applies them.
local function commit(list)
    local steps = {}
    for _, e in ipairs(list) do
        planSteps(e.c, e.plan, steps)
    end
    if #steps > 0 and not MySQL.transaction.await(steps) then
        return false, "could not save the change"
    end
    for _, e in ipairs(list) do
        apply(e.c, e.plan)
    end
    for _, e in ipairs(list) do
        push(e.c)
    end
    return true
end

-- Server API -------------------------------------------------------------------------------------

local function result(ok, v)
    if ok then
        return { ok = true, value = v }
    end
    return { ok = false, error = tostring(v or "failed") }
end

local function pocketsOf(src)
    local xPlayer = ASX.GetPlayerFromId(tonumber(src) or 0)
    return xPlayer and ("player:" .. xPlayer.citizenid) or nil
end

local function addItem(id, item, count, meta)
    local n = validCount(count)
    if not validInvId(id) or type(item) ~= "string" or n == nil then
        return false, "invalid request"
    end
    if encodeMeta(meta) == false then
        return false, "invalid metadata"
    end
    return withLocks({ id }, function()
        local c = load(id)
        if c == nil then
            return false, "no such container"
        end
        local plan = {}
        local ok, err = planAdd(c, plan, item, n, meta)
        if not ok then
            return false, err
        end
        return commit({ { c = c, plan = plan } })
    end)
end

local function removeItem(id, item, count)
    local n = validCount(count)
    if not validInvId(id) or type(item) ~= "string" or n == nil then
        return false, "invalid request"
    end
    return withLocks({ id }, function()
        local c = load(id)
        if c == nil then
            return false, "no such container"
        end
        local plan = {}
        local ok, err = planRemove(c, plan, item, n)
        if not ok then
            return false, err
        end
        return commit({ { c = c, plan = plan } })
    end)
end

local function count(id, item)
    local c = validInvId(id) and load(id) or nil
    local n = 0
    for _, s in pairs(c and c.slots or {}) do
        if s.item == item then
            n = n + s.count
        end
    end
    return n
end

--- Shop sale: money and items in one asx-core transaction. delta < 0 buys, delta > 0 sells.
local function trade(src, item, n, price, account, reason, selling)
    local id = pocketsOf(src)
    local total = validCount(price, 1000000000)
    n = validCount(n, 1000)
    if id == nil or n == nil or total == nil or ASXItems[item] == nil then
        return false, "invalid request"
    end
    return withLocks({ id }, function()
        local c = load(id)
        if c == nil then
            return false, "no pockets"
        end
        local plan = {}
        local ok, err
        if selling then
            ok, err = planRemove(c, plan, item, n)
        else
            ok, err = planAdd(c, plan, item, n)
        end
        if not ok then
            return false, err
        end
        local paid, perr = ASX.core("ChangeMoneyWith", src, account, selling and total or -total, reason or "shop", planSteps(c, plan))
        if not paid then
            return false, perr
        end
        apply(c, plan)
        push(c)
        return true
    end)
end

local function registerContainer(id, kind, label, slots, weight, owner)
    local s, w = validCount(slots, 200), math.tointeger(tonumber(weight))
    if not validInvId(id) or not KINDS[kind] or kind == "player" or type(label) ~= "string" or s == nil or w == nil or w < 0 or w > 10000000 then
        return false, "invalid container"
    end
    if containers[id] then
        return true
    end
    return withLocks({ id }, function()
        MySQL.query.await(
            "INSERT INTO asx_stashes (inv_id, kind, label, owner, max_slots, max_weight, created_at) VALUES (?, ?, ?, ?, ?, ?, ?) ON DUPLICATE KEY UPDATE label = VALUES(label), max_slots = VALUES(max_slots), max_weight = VALUES(max_weight)",
            { id, kind, label:sub(1, 64), type(owner) == "string" and owner or nil, s, w, os.time() }
        )
        return load(id) ~= nil
    end)
end

local function guard(fn)
    return function(...)
        if not trusted() then
            return { ok = false, error = "caller not allowed" }
        end
        return result(fn(...))
    end
end

exports("GetItems", function()
    return ASXItems
end)
exports("GetInventory", function(id)
    local c = validInvId(id) and load(id) or nil
    return c and snapshot(c) or nil
end)
exports("GetItemCount", count)
exports("CanCarry", function(id, item, n)
    local c = validInvId(id) and load(id) or nil
    n = validCount(n)
    return c ~= nil and n ~= nil and (planAdd(c, {}, item, n)) == true
end)
exports("PlayerInventoryId", pocketsOf)
exports("AddItem", guard(addItem))
exports("RemoveItem", guard(removeItem))
exports("BuyItem", guard(function(src, item, n, price, account, reason)
    return trade(src, item, n, price, account, reason, false)
end))
exports("SellItem", guard(function(src, item, n, price, account, reason)
    return trade(src, item, n, price, account, reason, true)
end))
local function openContainer(src, id)
    src = tonumber(src)
    if src == nil or pocketsOf(src) == nil then
        return false, "no character loaded"
    end
    local c = validInvId(id) and load(id) or nil
    if c == nil or c.kind == "player" then
        return false, "no such container"
    end
    openFor[src] = id
    local own = load(pocketsOf(src))
    TriggerClientEvent("asx:inventory:open", src, { player = own and snapshot(own), other = snapshot(c) })
    return true
end

exports("RegisterContainer", guard(registerContainer))
exports("OpenContainer", guard(openContainer))

-- Player requests ---------------------------------------------------------------------------------

--- A trunk stays usable only while its car is unlocked and close; anything else closes it.
local function trunkStillOpen(src, id)
    local plate = type(id) == "string" and id:match("^trunk:(.+)$")
    if plate == nil then
        return true
    end
    local found, car = pcall(function()
        return exports["asx-vehicles"]:NearestSpawned(src, ASXInventoryConfig.trunk.reach + 1.5)
    end)
    if found and type(car) == "table" and car.plate == plate and not car.locked then
        return true
    end
    openFor[src] = nil
    return false
end

--- Containers this player may touch right now.
local function allowed(src, id)
    return id == pocketsOf(src) or (id ~= nil and openFor[src] == id and trunkStillOpen(src, id))
end

lib.callback.register("asx:inventory:get", function(src)
    local id = pocketsOf(src)
    local c = id and load(id) or nil
    return c and { player = snapshot(c), other = openFor[src] and containers[openFor[src]] and snapshot(containers[openFor[src]]) or nil } or nil
end)

--- Moves count items from one slot to another, within or between allowed containers. Swaps when
--- the target holds a different item, merges into the same item up to its stack size.
lib.callback.register("asx:inventory:move", function(src, fromId, fromSlot, toId, toSlot, n)
    if not lib.throttle("asx:inventory:move", src, 10, 8) then
        return { ok = false, error = "slow down" }
    end
    fromSlot, toSlot = validCount(fromSlot, 200), validCount(toSlot, 200)
    if not allowed(src, fromId) or not allowed(src, toId) or fromSlot == nil or toSlot == nil then
        return { ok = false, error = "not allowed" }
    end
    if fromId == toId and fromSlot == toSlot then
        return { ok = true }
    end
    return result(withLocks({ fromId, toId }, function()
        local a, b = load(fromId), load(toId)
        if a == nil or b == nil or fromSlot > a.maxSlots or toSlot > b.maxSlots then
            return false, "no such slot"
        end
        local same = a == b
        local planA = {}
        local planB = same and planA or {}
        local src_ = current(a, planA, fromSlot)
        if src_ == nil then
            return false, "that slot is empty"
        end
        local amount = validCount(n, src_.count) or src_.count
        local dst = current(b, planB, toSlot)
        local def = ASXItems[src_.item] or { stack = 1 }
        if dst == nil then
            planB[toSlot] = { item = src_.item, count = amount, metadata = src_.metadata }
            planA[fromSlot] = src_.count > amount and { item = src_.item, count = src_.count - amount, metadata = src_.metadata } or false
        elseif dst.item == src_.item and dst.metadata == nil and src_.metadata == nil and def.stack > 1 then
            local take = math.min(amount, def.stack - dst.count)
            if take < 1 then
                return false, "that stack is full"
            end
            planB[toSlot] = { item = dst.item, count = dst.count + take }
            planA[fromSlot] = src_.count > take and { item = src_.item, count = src_.count - take } or false
        else
            if amount < src_.count then
                return false, "pick an empty slot to split"
            end
            planB[toSlot] = src_
            planA[fromSlot] = dst
        end
        if planWeight(b, planB) > b.maxWeight or (not same and planWeight(a, planA) > a.maxWeight) then
            return false, "too heavy"
        end
        local list = { { c = a, plan = planA } }
        if not same then
            list[2] = { c = b, plan = planB }
        end
        return commit(list)
    end))
end)

lib.callback.register("asx:inventory:use", function(src, slot)
    if not lib.throttle("asx:inventory:use", src, 4, 2) then
        return { ok = false, error = "slow down" }
    end
    local id = pocketsOf(src)
    slot = validCount(slot, 200)
    if id == nil or slot == nil then
        return { ok = false, error = "not allowed" }
    end
    return result(withLocks({ id }, function()
        local c = load(id)
        local s = c and c.slots[slot]
        if s == nil then
            return false, "that slot is empty"
        end
        local def = ASXItems[s.item] or {}
        if ASX.core("IsItemUsable", s.item) ~= true then
            return false, "you cannot use that"
        end
        if def.consume then
            local plan = { [slot] = s.count > 1 and { item = s.item, count = s.count - 1, metadata = s.metadata } or false }
            local ok, err = commit({ { c = c, plan = plan } })
            if not ok then
                return false, err
            end
        end
        ASX.core("UseItem", src, s.item, { slot = slot, metadata = s.metadata })
        return true
    end))
end)

lib.callback.register("asx:inventory:close", function(src)
    openFor[src] = nil
    return { ok = true }
end)

local knownTrunks = {}

--- Opens the trunk of the closest spawned owned vehicle within reach, when it is unlocked.
--- asx-vehicles is optional: without it there are no owned cars and no trunks.
lib.callback.register("asx:inventory:trunk", function(src)
    if not lib.throttle("asx:inventory:trunk", src, 3, 2) then
        return { ok = false, error = "slow down" }
    end
    if pocketsOf(src) == nil then
        return { ok = false, error = "no character loaded" }
    end
    local T = ASXInventoryConfig.trunk
    local found, car = pcall(function()
        return exports["asx-vehicles"]:NearestSpawned(src, T.reach)
    end)
    if not found or type(car) ~= "table" or type(car.plate) ~= "string" then
        return { ok = false, error = "no vehicle close enough" }
    end
    if car.locked then
        return { ok = false, error = "that vehicle is locked" }
    end
    local id = "trunk:" .. car.plate
    -- One database insert per trunk per server run keeps this request short.
    if not knownTrunks[id] then
        local ok, err = registerContainer(id, "trunk", "Trunk " .. car.plate, T.slots, T.weight)
        if not ok then
            return { ok = false, error = err or "the trunk could not be opened" }
        end
        knownTrunks[id] = true
    end
    return result(openContainer(src, id))
end)

-- Food and drink: using one eats or drinks it (the slot already lost one).
local FOOD = { bread = "You eat the bread.", sandwich = "You eat the sandwich.", water = "You drink the water.", coffee = "You drink the coffee." }
for item, text in pairs(FOOD) do
    ASX.RegisterUsableItem(item, function(src)
        lib.notify(text, src)
    end)
end

-- Lifecycle --------------------------------------------------------------------------------------

AddEventHandler("asx:playerLoaded", function(src)
    local id = pocketsOf(src)
    local c = id and load(id) or nil
    if c then
        TriggerClientEvent("asx:inventory:update", src, snapshot(c))
    end
end)

local function forget(src)
    src = tonumber(src) or 0
    openFor[src] = nil
end

AddEventHandler("asx:playerLogout", function(src)
    forget(src)
end)
AddEventHandler("playerDropped", function(playerId)
    forget(playerId or source)
end)

-- Pockets of characters nobody plays are dropped from memory every few minutes.
CreateThread(function()
    while true do
        Wait(300000)
        for id in pairs(containers) do
            local cid = id:match("^player:(.+)$")
            if cid and not locks[id] and ASX.GetPlayerFromCitizenId(cid) == nil then
                containers[id] = nil
            end
        end
    end
end)
