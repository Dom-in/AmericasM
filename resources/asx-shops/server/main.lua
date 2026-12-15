-- Purchases: the client names a shop, an item and a count; the server checks the player stands at
-- that shop, reads the price from its own catalog, checks licences and lets asx-inventory charge
-- and hand over the items in one transaction.

local shops = {}
for _, loc in ipairs(ASXShopsConfig.locations) do
    shops[loc.id] = loc
end

local function catalogOf(shop)
    local out = {}
    for _, entry in ipairs(ASXShopsConfig.catalogs[shop.catalog] or {}) do
        local def = ASXItems[entry.item]
        if def then
            out[#out + 1] = {
                item = entry.item, label = def.label, price = entry.price, weight = def.weight,
                description = def.description, license = entry.license, icon = def.icon,
            }
        end
    end
    return out
end

local function near(src, shop)
    if type(GetPlayerCoords) ~= "function" then
        return false
    end
    local x, y, z = GetPlayerCoords(src)
    if not (tonumber(x) and tonumber(y) and tonumber(z)) then
        return false
    end
    local dx, dy, dz = x - shop.x, y - shop.y, z - shop.z
    local reach = ASXShopsConfig.interactDistance + 2.0 -- network position lags a little
    return dx * dx + dy * dy + dz * dz <= reach * reach
end

local function onDuty(xPlayer, job)
    local j = xPlayer.getJob()
    return type(j) == "table" and j.name == job and j.onduty == true
end

local function hasLicense(xPlayer, license)
    if license == nil then
        return true
    end
    local licenses = xPlayer.getMeta("licenses")
    return type(licenses) == "table" and licenses[license] == true
end

lib.callback.register("asx:shops:open", function(src, shopId)
    local shop = shops[shopId]
    local xPlayer = ASX.GetPlayerFromId(src)
    if shop == nil or xPlayer == nil then
        return { ok = false, error = "this shop is closed" }
    end
    if not near(src, shop) then
        return { ok = false, error = "you are too far away" }
    end
    if shop.job and not onDuty(xPlayer, shop.job) then
        return { ok = false, error = "for staff on duty only" }
    end
    local items = catalogOf(shop)
    for _, it in ipairs(items) do
        it.locked = not hasLicense(xPlayer, it.license)
    end
    return { ok = true, shop = { id = shop.id, label = shop.label }, company = shop.job and (xPlayer.getJob().label or shop.job) or nil, items = items, cash = ASX.core("GetMoney", src, "cash") or 0, bank = ASX.core("GetMoney", src, "bank") or 0 }
end)

lib.callback.register("asx:shops:buy", function(src, shopId, item, count, account)
    if not lib.throttle("asx:shops:buy", src, 10, 4) then
        return { ok = false, error = "slow down" }
    end
    local shop = shops[shopId]
    local xPlayer = ASX.GetPlayerFromId(src)
    count = math.tointeger(tonumber(count))
    if shop == nil or xPlayer == nil or count == nil or count < 1 or count > ASXShopsConfig.maxPerPurchase then
        return { ok = false, error = "invalid purchase" }
    end
    if shop.job == nil and account ~= "cash" and account ~= "bank" then
        return { ok = false, error = "pay with cash or card" }
    end
    if not near(src, shop) then
        return { ok = false, error = "you are too far away" }
    end
    if shop.job and not onDuty(xPlayer, shop.job) then
        return { ok = false, error = "for staff on duty only" }
    end
    local entry
    for _, e in ipairs(ASXShopsConfig.catalogs[shop.catalog] or {}) do
        if e.item == item then
            entry = e
        end
    end
    if entry == nil then
        return { ok = false, error = "not sold here" }
    end
    if not hasLicense(xPlayer, entry.license) then
        return { ok = false, error = "you need a licence for that" }
    end
    local total = entry.price * count
    if shop.job then
        -- The company pays first; the money goes back if the items do not fit.
        local paid, why = ASX.core("RemoveSocietyMoney", shop.job, total, shop.label .. ": " .. count .. " x " .. item)
        if not paid then
            return { ok = false, error = why == "busy" and "busy" or "the company cannot afford that" }
        end
        local pockets = exports["asx-inventory"]:PlayerInventoryId(src)
        local r = pockets and exports["asx-inventory"]:AddItem(pockets, item, count) or nil
        if type(r) ~= "table" or not r.ok then
            ASX.core("AddSocietyMoney", shop.job, total, shop.label .. ": refund")
            local err = type(r) == "table" and r.error or "the purchase failed"
            return { ok = false, error = (err == "not enough space" or err == "too heavy") and "you cannot carry that much" or err }
        end
        return { ok = true, total = total, company = true, cash = ASX.core("GetMoney", src, "cash") or 0, bank = ASX.core("GetMoney", src, "bank") or 0 }
    end
    local r = exports["asx-inventory"]:BuyItem(src, item, count, total, account, shop.label)
    if type(r) ~= "table" or not r.ok then
        local err = type(r) == "table" and r.error or "the purchase failed"
        if err == "insufficient funds" then
            err = account == "cash" and "not enough cash" or "not enough money in the bank"
        elseif err == "not enough space" or err == "too heavy" then
            err = "you cannot carry that much"
        end
        return { ok = false, error = err }
    end
    return { ok = true, total = total, cash = ASX.core("GetMoney", src, "cash") or 0, bank = ASX.core("GetMoney", src, "bank") or 0 }
end)

exports("GetShops", function()
    local out = {}
    for _, shop in ipairs(ASXShopsConfig.locations) do
        out[#out + 1] = { id = shop.id, label = shop.label, x = shop.x, y = shop.y, z = shop.z, items = catalogOf(shop) }
    end
    return out
end)
