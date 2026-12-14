-- Shops. Prices are per item and only ever read on the server. Every location was stood on in
-- game; add new ones the same way (stand there, read the server position).
ASXShopsConfig = {
    interactDistance = 4.0, -- metres from the shop point the server accepts a purchase
    maxPerPurchase = 50,

    catalogs = {
        market = {
            { item = "water", price = 4 },
            { item = "bread", price = 3 },
            { item = "sandwich", price = 7 },
            { item = "coffee", price = 5 },
            { item = "bandage", price = 25 },
            { item = "phone", price = 450 },
        },
        hardware = {
            { item = "lockpick", price = 60 },
            { item = "repairkit", price = 320 },
            { item = "fuelcan", price = 90 },
            { item = "radio", price = 140 },
            { item = "water", price = 4 },
        },
        weapons = {
            { item = "weapon_pistol", price = 1200, license = "weapon" },
            { item = "ammo_pistol", price = 2 },
        },
    },

    locations = {
        {
            id = "downtown_market",
            label = "Downtown 24/7 Market",
            catalog = "market",
            x = -5348.0, y = 3505.0, z = 66.8,
            marker = { x = -5347.3, y = 3502.7, z = 66.8 },
        },
        {
            id = "alpha_station_store",
            label = "Alpha Gas Station",
            catalog = "hardware",
            x = -5285.5, y = 3507.0, z = 65.7,
        },
        {
            id = "westside_sporting",
            label = "Westside Sporting Goods",
            catalog = "weapons",
            x = -5294.6, y = 3496.5, z = 65.8,
        },
    },
}
