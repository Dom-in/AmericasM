-- Calls made the way a community script written for the ESX surface would make them.
exports("EsxItems", function(src)
    local xPlayer = ESX.GetPlayerFromId(src)
    if xPlayer == nil then
        return { error = "no player" }
    end
    local out = {}
    out.canCarry = xPlayer.canCarryItem("bread", 3)
    out.added = xPlayer.addInventoryItem("bread", 3)
    out.count = xPlayer.getInventoryItem("bread").count
    out.label = xPlayer.getInventoryItem("bread").label
    out.has = xPlayer.hasItem("bread", 2)
    out.minimal = xPlayer.getInventory(true).bread
    out.removed = xPlayer:removeInventoryItem("bread", 1)
    out.after = xPlayer.getInventoryItem("bread").count
    out.tooMany = xPlayer.removeInventoryItem("bread", 99)
    out.weight = xPlayer.getWeight()
    out.maxWeight = xPlayer.getMaxWeight()
    return out
end)

-- The weapon, place, name and save helpers, in a call of their own (each call has a budget of
-- database calls per tick).
exports("EsxMore", function(src)
    local xPlayer = ESX.GetPlayerFromId(src)
    if xPlayer == nil then
        return { error = "no player" }
    end
    local out = {}
    out.itemLabel = ESX.GetItemLabel("bread")
    out.noLabel = ESX.GetItemLabel("no_such_item")
    out.addWeapon = xPlayer.addWeapon("WEAPON_PISTOL", 12)
    out.addNotWeapon = xPlayer.addWeapon("bread", 1)
    out.hasWeapon = xPlayer.hasWeapon("WEAPON_PISTOL")
    local _, w = xPlayer.getWeapon("WEAPON_PISTOL")
    out.weaponAmmo = w and w.ammo
    out.weaponLabel = w and w.label
    out.loadout = #xPlayer.getLoadout()
    out.addAmmo = xPlayer.addWeaponAmmo("WEAPON_PISTOL", 8)
    out.removeAmmo = xPlayer.removeWeaponAmmo("WEAPON_PISTOL", 5)
    _, w = xPlayer.getWeapon("WEAPON_PISTOL")
    out.ammoAfter = w and w.ammo
    out.removeWeapon = xPlayer.removeWeapon("WEAPON_PISTOL")
    out.hasAfter = xPlayer.hasWeapon("WEAPON_PISTOL")
    out.loadoutAfter = #xPlayer.getLoadout()
    xPlayer.setName("Nick")
    out.name = xPlayer.getName()
    out.setCoords = xPlayer.setCoords({ x = -5351.0, y = 3492.5, z = 66.8, heading = 90.0 })
    out.badCoords = xPlayer.setCoords({ x = 999999.0, y = 0.0, z = 0.0 })
    out.saved = ESX.SavePlayer(xPlayer)
    local cbSaved
    ESX.SavePlayers(function(ok) cbSaved = ok end)
    out.savedAll = cbSaved
    return out
end)

-- Big replies and events, larger than one engine event can carry.
local function rows(n)
    local out = {}
    for i = 1, n do
        out[i] = { slot = i, item = "water", label = "Water bottle " .. i, count = i * 3, note = 'quote " and \\ ok' }
    end
    return out
end

lib.callback.register("asx:integration:big", function(_, n)
    return { ok = true, rows = rows(tonumber(n) or 0) }
end)

exports("PushBig", function(src, n)
    TriggerClientEvent("asx:integration:pushed", src, { rows = rows(n) }, "after")
    return true
end)

-- For torture tests: what the database itself holds, read past the inventory's memory.
exports("DbItemCount", function(invId, item)
    local n = MySQL.scalar.await("SELECT COALESCE(SUM(count), 0) FROM asx_inventory WHERE inv_id = ? AND item = ?", { invId, item })
    return math.tointeger(tonumber(n)) or 0
end)

-- For torture tests: the server's own "player left" event, as a disconnect raises it.
exports("Drop", function(src)
    TriggerEvent("playerDropped", src, "torture test")
    return true
end)

-- For tests: the bytes a value takes in one engine event.
exports("WireSize", function(v)
    return ASX.WireSize(v)
end)
