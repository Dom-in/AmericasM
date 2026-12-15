-- Homes. Buying and selling move the money and the ownership in one transaction; a per-home
-- lock and the ownership check stop two players buying the same unit.

local C = ASXHousingConfig
local units = {}   -- id -> { unit, building id, building }
local working = {} -- home id -> true while a purchase or sale runs

local inside = {}  -- src -> home id while inside
local nextBucket = C.bucketBase

local bids = {}
for bid in pairs(C.buildings) do
    bids[#bids + 1] = bid
end
table.sort(bids) -- the same home gets the same world every run
for _, bid in ipairs(bids) do
    for _, u in ipairs(C.buildings[bid].units) do
        nextBucket = nextBucket + 1
        units[u.id] = { unit = u, bid = bid, building = C.buildings[bid], bucket = nextBucket }
    end
end

local function db(fn, ...)
    local ok, a = pcall(fn, ...)
    if not ok then
        local msg = tostring(a)
        if msg:find("CreateThread", 1, true) or msg:find("DB calls per tick", 1, true) then
            return nil, "busy"
        end
        print(("[asx-housing] database error: %s"):format(msg))
        return nil, "failed"
    end
    return a
end

local function near(src, b)
    local x, y, z = GetPlayerCoords(src)
    if not tonumber(x) then
        return false
    end
    local dx, dy, dz = x - b.x, y - b.y, z - b.z
    return dx * dx + dy * dy + dz * dz <= (C.reach + 2) ^ 2
end

local function storageId(id)
    return "home:" .. id
end

local function rows(bid)
    local ids, marks = {}, {}
    for _, u in ipairs(C.buildings[bid].units) do
        ids[#ids + 1] = u.id
        marks[#marks + 1] = "?"
    end
    return db(MySQL.query.await, ("SELECT id, owner FROM asx_properties WHERE id IN (%s)"):format(table.concat(marks, ", ")), ids)
end

local function hasAccess(citizenid, id)
    local r = db(MySQL.single.await, [[
        SELECT (SELECT COUNT(*) FROM asx_properties WHERE id = ? AND owner = ?)
             + (SELECT COUNT(*) FROM asx_property_keys WHERE property_id = ? AND citizenid = ?) AS n]], { id, citizenid, id, citizenid })
    return r ~= nil and (tonumber(r.n) or 0) > 0
end

local function state(src, bid)
    local xPlayer = ASX.GetPlayerFromId(src)
    local owners = {}
    for _, r in ipairs(rows(bid) or {}) do
        owners[r.id] = r.owner
    end
    local keys = {}
    for _, r in ipairs(db(MySQL.query.await, "SELECT property_id FROM asx_property_keys WHERE citizenid = ?", { xPlayer.citizenid }) or {}) do
        keys[r.property_id] = true
    end
    local b, list = C.buildings[bid], {}
    for _, u in ipairs(b.units) do
        local owner = owners[u.id]
        list[#list + 1] = {
            id = u.id, label = u.label, price = u.price, slots = u.slots,
            mine = owner == xPlayer.citizenid, key = keys[u.id] == true, free = owner == nil,
            sellFor = math.floor(u.price * C.sellBack),
        }
    end
    return {
        ok = true, building = bid, label = b.label, units = list,
        cash = ASX.core("GetMoney", src, "cash") or 0, bank = ASX.core("GetMoney", src, "bank") or 0,
    }
end

local function session(src, bid)
    if not lib.throttle("asx:housing", src, 8, 3) then
        return nil, "slow down"
    end
    local b = C.buildings[bid]
    if b == nil or ASX.GetPlayerFromId(src) == nil then
        return nil, "invalid request"
    end
    if not near(src, b) then
        return nil, "you are too far away"
    end
    return b
end

local function reply(src, bid, ok, err)
    local res = state(src, bid)
    if not ok then
        res.ok, res.error = false, err == "insufficient funds" and "not enough money" or (err or "failed")
    end
    return res
end

local function locked(id, fn)
    if working[id] then
        return false, "busy"
    end
    working[id] = true
    local ok, a, b = pcall(fn)
    working[id] = nil
    if not ok then
        print(("[asx-housing] error: %s"):format(tostring(a)))
        return false, "failed"
    end
    return a, b
end

lib.callback.register("asx:housing:open", function(src, bid)
    local b, err = session(src, bid)
    if b == nil then
        return { ok = false, error = err }
    end
    return state(src, bid)
end)

lib.callback.register("asx:housing:buy", function(src, bid, id, account)
    local b, err = session(src, bid)
    local entry = units[id]
    if b == nil or entry == nil or entry.bid ~= bid then
        return { ok = false, error = err or "invalid home" }
    end
    local xPlayer = ASX.GetPlayerFromId(src)
    return reply(src, bid, locked(id, function()
        local r = db(MySQL.single.await, "SELECT (SELECT owner FROM asx_properties WHERE id = ?) AS owner, (SELECT COUNT(*) FROM asx_properties WHERE owner = ?) AS n", { id, xPlayer.citizenid })
        if r == nil then
            return false, "busy"
        end
        if r.owner ~= nil then
            return false, "that home is already sold"
        end
        if (tonumber(r.n) or 0) >= C.maxHomes then
            return false, ("you can own up to %d homes"):format(C.maxHomes)
        end
        local u = entry.unit
        local ok, e = ASX.core("ChangeMoneyWith", src, account == "cash" and "cash" or "bank", -u.price, "Bought " .. entry.building.label .. " · " .. u.label, {
            { query = "UPDATE asx_properties SET owner = ?, purchase_price = ?, purchased_at = ? WHERE id = ? AND owner IS NULL", values = { xPlayer.citizenid, u.price, os.time(), id } },
        })
        if ok then
            exports["asx-inventory"]:RegisterContainer(storageId(id), "property", u.label .. " storage", u.slots, u.weight)
        end
        return ok, e
    end))
end)

lib.callback.register("asx:housing:sell", function(src, bid, id)
    local b, err = session(src, bid)
    local entry = units[id]
    if b == nil or entry == nil or entry.bid ~= bid then
        return { ok = false, error = err or "invalid home" }
    end
    local xPlayer = ASX.GetPlayerFromId(src)
    return reply(src, bid, locked(id, function()
        local r = db(MySQL.single.await, "SELECT owner, purchase_price FROM asx_properties WHERE id = ?", { id })
        if r == nil or r.owner ~= xPlayer.citizenid then
            return false, "you do not own that home"
        end
        local refund = math.floor((tonumber(r.purchase_price) or 0) * C.sellBack)
        return ASX.core("ChangeMoneyWith", src, "bank", refund, "Sold " .. entry.unit.label, {
            { query = "UPDATE asx_properties SET owner = NULL, purchase_price = 0, purchased_at = NULL WHERE id = ? AND owner = ?", values = { id, xPlayer.citizenid } },
        })
    end))
end)

lib.callback.register("asx:housing:storage", function(src, bid, id)
    local b, err = session(src, bid)
    local entry = units[id]
    if b == nil or entry == nil or entry.bid ~= bid then
        return { ok = false, error = err or "invalid home" }
    end
    local xPlayer = ASX.GetPlayerFromId(src)
    if not hasAccess(xPlayer.citizenid, id) then
        return { ok = false, error = "you have no key for that home" }
    end
    local u = entry.unit
    local r = exports["asx-inventory"]:RegisterContainer(storageId(id), "property", u.label .. " storage", u.slots, u.weight)
    if type(r) == "table" and r.ok then
        r = exports["asx-inventory"]:OpenContainer(src, storageId(id))
    end
    if type(r) == "table" and r.ok then
        return { ok = true }
    end
    return { ok = false, error = type(r) == "table" and r.error or "storage unavailable" }
end)

lib.callback.register("asx:housing:givekey", function(src, bid, id, target)
    local b, err = session(src, bid)
    local entry = units[id]
    if b == nil or entry == nil or entry.bid ~= bid then
        return { ok = false, error = err or "invalid home" }
    end
    local xPlayer, other = ASX.GetPlayerFromId(src), ASX.GetPlayerFromId(tonumber(target) or -1)
    if other == nil or other.citizenid == xPlayer.citizenid or not near(other.source, b) then
        return reply(src, bid, false, "they need to be here with you")
    end
    local r = db(MySQL.single.await, "SELECT owner FROM asx_properties WHERE id = ?", { id })
    if r == nil or r.owner ~= xPlayer.citizenid then
        return reply(src, bid, false, "you do not own that home")
    end
    local ok = db(MySQL.query.await,
        "INSERT INTO asx_property_keys (property_id, citizenid, created_at) VALUES (?, ?, ?) ON DUPLICATE KEY UPDATE created_at = VALUES(created_at)",
        { id, other.citizenid, os.time() })
    if ok ~= nil then
        TriggerClientEvent("asx:housing:notice", other.source, ("You got a key for %s."):format(entry.unit.label))
    end
    return reply(src, bid, ok ~= nil, "busy")
end)

lib.callback.register("asx:housing:takekeys", function(src, bid, id)
    local b, err = session(src, bid)
    local entry = units[id]
    if b == nil or entry == nil or entry.bid ~= bid then
        return { ok = false, error = err or "invalid home" }
    end
    local xPlayer = ASX.GetPlayerFromId(src)
    local r = db(MySQL.single.await, "SELECT owner FROM asx_properties WHERE id = ?", { id })
    if r == nil or r.owner ~= xPlayer.citizenid then
        return reply(src, bid, false, "you do not own that home")
    end
    return reply(src, bid, db(MySQL.update.await, "DELETE FROM asx_property_keys WHERE property_id = ?", { id }) ~= nil, "busy")
end)

CreateThread(function()
    local steps = {}
    for id in pairs(units) do
        steps[#steps + 1] = { query = "INSERT INTO asx_properties (id) VALUES (?) ON DUPLICATE KEY UPDATE id = id", values = { id } }
    end
    if not MySQL.transaction.await(steps) then
        print("[asx-housing] could not register the homes")
    end
end)

-- Inside a home -------------------------------------------------------------------------------------

local function leave(src)
    if inside[src] then
        inside[src] = nil
        pcall(SetPlayerRoutingBucket, src, 0)
        return true
    end
    return false
end

--- Goes inside a home the player owns or holds a key for: a world of its own.
lib.callback.register("asx:housing:enter", function(src, bid, id)
    local b, err = session(src, bid)
    local entry = units[id]
    if b == nil or entry == nil or entry.bid ~= bid then
        return { ok = false, error = err or "invalid home" }
    end
    if not hasAccess(ASX.GetPlayerFromId(src).citizenid, id) then
        return { ok = false, error = "you have no key for that home" }
    end
    if GetPlayerRoutingBucket(src) ~= 0 and not inside[src] then
        return { ok = false, error = "you cannot go in from here" }
    end
    inside[src] = id
    SetPlayerRoutingBucket(src, entry.bucket)
    return { ok = true, home = entry.unit.label }
end)

lib.callback.register("asx:housing:leave", function(src)
    return { ok = leave(src) }
end)

-- Wardrobe: outfits saved on the character, worn inside any home they can enter -------------------

local OUTFIT_KEYS = { "hair", "hairColor", "beard", "eyebrows", "top", "pants", "shoes", "accessories", "hat", "glasses", "undershirt" }

--- What the player wears now: the platform's appearance state, else the saved skin.
local function currentSkin(src, citizenid)
    local okBag, bag = pcall(GetStateBag, "player:" .. src, "character:appearance")
    local skin = okBag and type(bag) == "string" and ASXJson.decode(bag) or (okBag and type(bag) == "table" and bag) or nil
    if type(skin) ~= "table" then
        local raw = db(MySQL.scalar.await, "SELECT skin FROM asx_characters WHERE citizenid = ?", { citizenid })
        skin = type(raw) == "string" and ASXJson.decode(raw) or nil
    end
    return type(skin) == "table" and skin or nil
end

local function wardrobe(src)
    if not inside[src] then
        return nil, "use the wardrobe inside your home"
    end
    if not lib.throttle("asx:housing", src, 8, 3) then
        return nil, "slow down"
    end
    local p = ASX.GetPlayerFromId(src)
    local list = p and p.getMeta("outfits")
    return p, type(list) == "table" and list or {}
end

local function names(list)
    local out = {}
    for i, o in ipairs(list) do
        out[i] = o.name
    end
    return out
end

local function findOutfit(list, name)
    for i, o in ipairs(list) do
        if o.name == name then
            return i
        end
    end
end

local function cleanName(name)
    name = type(name) == "string" and name:gsub("[^%w %-']", ""):sub(1, 24) or ""
    local words = {}
    for w in name:gmatch("%S+") do
        words[#words + 1] = w
    end
    return table.concat(words, " ")
end

lib.callback.register("asx:housing:outfits", function(src)
    local p, list = wardrobe(src)
    if p == nil then
        return { ok = false, error = list }
    end
    return { ok = true, outfits = names(list) }
end)

lib.callback.register("asx:housing:outfit:save", function(src, name)
    local p, list = wardrobe(src)
    if p == nil then
        return { ok = false, error = list }
    end
    name = cleanName(name)
    if name == "" then
        return { ok = false, error = "give the outfit a name" }
    end
    local skin = currentSkin(src, p.citizenid)
    if skin == nil then
        return { ok = false, error = "nothing to save yet" }
    end
    local outfit = { name = name }
    for _, k in ipairs(OUTFIT_KEYS) do
        local v = math.tointeger(tonumber(skin[k]))
        if v and v >= 0 and v <= 4096 then
            outfit[k] = v
        end
    end
    local at = findOutfit(list, name)
    if at == nil and #list >= C.maxOutfits then
        return { ok = false, error = "the wardrobe is full" }
    end
    list[at or #list + 1] = outfit
    ASX.core("SetMetadata", src, "outfits", list)
    return { ok = true, outfits = names(list) }
end)

lib.callback.register("asx:housing:outfit:wear", function(src, name)
    local p, list = wardrobe(src)
    if p == nil then
        return { ok = false, error = list }
    end
    local at = findOutfit(list, cleanName(name))
    if at == nil then
        return { ok = false, error = "no outfit by that name" }
    end
    -- The outfit goes over what the character is now, so their model and face stay.
    local skin = currentSkin(src, p.citizenid) or {}
    for _, k in ipairs(OUTFIT_KEYS) do
        if list[at][k] ~= nil then
            skin[k] = list[at][k]
        end
    end
    local ok, err = ASX.core("SetSkin", src, skin)
    if not ok then
        return { ok = false, error = err or "try again" }
    end
    return { ok = true, wearing = list[at].name }
end)

lib.callback.register("asx:housing:outfit:delete", function(src, name)
    local p, list = wardrobe(src)
    if p == nil then
        return { ok = false, error = list }
    end
    local at = findOutfit(list, cleanName(name))
    if at == nil then
        return { ok = false, error = "no outfit by that name" }
    end
    table.remove(list, at)
    ASX.core("SetMetadata", src, "outfits", list)
    return { ok = true, outfits = names(list) }
end)

AddEventHandler("asx:playerLogout", function(src)
    leave(tonumber(src))
end)
AddEventHandler("playerDropped", function()
    inside[tonumber(source) or -1] = nil
end)

exports("InsideHome", function(src)
    return inside[tonumber(src)]
end)

exports("GetHomes", function(citizenid)
    if type(citizenid) ~= "string" then
        return {}
    end
    return db(MySQL.query.await, [[
        SELECT p.id, CASE WHEN p.owner = ? THEN 1 ELSE 0 END AS owner FROM asx_properties p
        LEFT JOIN asx_property_keys k ON k.property_id = p.id AND k.citizenid = ?
        WHERE p.owner = ? OR k.citizenid IS NOT NULL]], { citizenid, citizenid, citizenid }) or {}
end)

exports("HasAccess", function(citizenid, id)
    return type(citizenid) == "string" and units[id] ~= nil and hasAccess(citizenid, id)
end)
