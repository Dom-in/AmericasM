-- Server-authoritative typed shop handler for `example-typed-events`.
-- Typed event validation guarantees `item_id`, `quantity`, `payment`, `tags`, and `meta`
-- match `resource.toml` BEFORE this handler executes, while this handler enforces
-- server-side catalog pricing, authorization, and order accounting.

local CATALOG = {
    medkit = { price = 150, vip_only = false },
    repair_kit = { price = 250, vip_only = false },
    armored_vest = { price = 900, vip_only = true },
}

local order_seq = 0
local handler_invocations = 0
local last_order = nil

local function send_receipt(target, ok, order_id, total_cost, reason)
    TriggerClientEvent("shop:receipt", target, {
        __am_typed_v = 1,
        fields = {
            ok = ok,
            order_id = order_id,
            total_cost = total_cost,
            reason = reason,
        },
    })
end

RegisterNetEvent("shop:purchase", function(item_id, quantity, payment, tags, meta)
    local src = source
    handler_invocations = handler_invocations + 1

    -- Server-side catalog lookup (never trust client-provided prices or item existence).
    local entry = CATALOG[item_id]
    if not entry then
        send_receipt(src, false, nil, 0, "unknown catalog item")
        return
    end

    -- Server-side authorization check (complements typed schema validation).
    if entry.vip_only and not IsPlayerAceAllowed(src, "shop.vip") then
        send_receipt(src, false, nil, 0, "vip permission required")
        return
    end

    order_seq = order_seq + 1
    local order_id = string.format("ORD-%04d", order_seq)
    local total = entry.price * quantity
    local shop_id = (type(meta) == "table" and meta.shop_id) or "default"
    last_order = {
        src = src,
        order_id = order_id,
        item_id = item_id,
        quantity = quantity,
        payment = payment,
        total_cost = total,
        shop_id = shop_id,
        tag_count = (type(tags) == "table" and #tags) or 0,
    }
    send_receipt(src, true, order_id, total, "purchased via " .. payment .. " at " .. shop_id)
end)

exports("getStats", function()
    return {
        invocations = handler_invocations,
        order_seq = order_seq,
        last_order = last_order,
    }
end)
