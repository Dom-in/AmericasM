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
