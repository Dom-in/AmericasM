-- Exercise typed event server handler and verify zero VM quarantine or handle leaks on unload.
Test.connectPlayer(7, "Buyer")
Test.triggerServerEvent(7, "shop:purchase", {
    __am_typed_v = 2,
    fields = {
        item_id = "medkit",
        quantity = 2,
        payment = "cash",
        tags = { "urgent" },
        meta = { shop_id = "downtown", gift = false },
    },
})
Test.triggerServerEvent(7, "shop:purchase", {
    __am_typed_v = 2,
    fields = {
        item_id = "unknown_item",
        quantity = 1,
        payment = "cash",
        tags = { "standard" },
        meta = { shop_id = "downtown", gift = false },
    },
})
Test.advanceTicks(5)
