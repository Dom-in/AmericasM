-- Client script for `example-typed-events`.
-- Demonstrates sending a versioned typed C2S request and handling a typed S2C receipt.

local last_receipt = nil

RegisterNetEvent("shop:receipt", function(ok, order_id, total_cost, reason)
    if type(ok) == "table" and type(ok.fields) == "table" then
        local f = ok.fields
        ok, order_id, total_cost, reason = f.ok, f.order_id, f.total_cost, f.reason
    end
    last_receipt = {
        ok = ok,
        order_id = order_id,
        total_cost = total_cost,
        reason = reason,
    }
    print(string.format("[shop] ok=%s order=%s total=%d (%s)", tostring(ok), tostring(order_id), tonumber(total_cost) or 0, tostring(reason)))
end)

exports("requestPurchase", function(item_id, quantity, payment, shop_id)
    TriggerServerEvent("shop:purchase", {
        __am_typed_v = 2,
        fields = {
            item_id = item_id,
            quantity = quantity,
            payment = payment,
            meta = { shop_id = shop_id, gift = false },
        },
    })
end)

exports("getLastReceipt", function()
    return last_receipt
end)
