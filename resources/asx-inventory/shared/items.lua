-- Item definitions. weight is grams for one; stack is the most one slot holds (1 = each item is
-- its own slot and may carry metadata such as a serial). consume = removed by one when used.
ASXItems = {
    bread = { label = "Bread", weight = 150, stack = 20, consume = true, description = "Fills you up." },
    water = { label = "Water", weight = 500, stack = 10, consume = true, description = "A bottle of water." },
    sandwich = { label = "Sandwich", weight = 250, stack = 10, consume = true },
    coffee = { label = "Coffee", weight = 300, stack = 10, consume = true },
    bandage = { label = "Bandage", weight = 100, stack = 10, consume = true },
    medkit = { label = "First Aid Kit", weight = 1000, stack = 5, consume = true },
    phone = { label = "Phone", weight = 200, stack = 1 },
    radio = { label = "Radio", weight = 400, stack = 1 },
    lockpick = { label = "Lockpick", weight = 100, stack = 10, consume = true },
    repairkit = { label = "Repair Kit", weight = 2500, stack = 2, consume = true },
    fuelcan = { label = "Fuel Can", weight = 4000, stack = 1 },
    id_card = { label = "ID Card", weight = 10, stack = 1 },
    driver_license = { label = "Driver License", weight = 10, stack = 1 },
    weapon_pistol = { label = "Pistol", weight = 1100, stack = 1, license = "weapon" },
    ammo_pistol = { label = "Pistol Ammo", weight = 10, stack = 250 },
}

ASXInventoryConfig = {
    hotbarSlots = 5,
    dropSlots = 30,
    dropWeight = 1000000,
    dropLifetimeSeconds = 900,
    maxMetadataBytes = 2048,
    -- Car trunks: reach in metres from the player to the car, then size and weight in grams.
    trunk = { reach = 3.5, slots = 20, weight = 50000 },
}
