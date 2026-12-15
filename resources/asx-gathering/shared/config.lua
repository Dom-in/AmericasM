-- Fishing and mining. Each activity has a tool, how long one try takes, what it can give
-- (weights add up to the odds), what the buyer pays, and its spots.
--
-- PLACEHOLDER SPOTS: no pier or quarry has been stood on in game yet. Each spot sits about
-- 15 m from a surveyed spot (Truck Route, Roadworks) and is only an interaction point: nobody is
-- moved there. Move one by editing its line once a real spot is surveyed.
ASXGatheringConfig = {
    reach = 4.0,
    activities = {
        fishing = {
            label = "Fishing", tool = "fishing_rod", seconds = 8,
            yields = {
                { item = "fish", weight = 70 },
                { item = "fish_large", weight = 20 },
                { item = "old_boot", weight = 10 },
            },
            buys = { fish = 35, fish_large = 90 },
            spots = {
                { label = "Fishing spot", x = -5311.0, y = 3400.0, z = 65.2 }, -- placeholder, south of Truck Route
            },
        },
        mining = {
            label = "Mining", tool = "pickaxe", seconds = 10,
            yields = {
                { item = "stone", weight = 60 },
                { item = "iron_ore", weight = 32 },
                { item = "gold_nugget", weight = 8 },
            },
            buys = { stone = 5, iron_ore = 40, gold_nugget = 220 },
            spots = {
                { label = "Quarry", x = -5266.5, y = 3433.3, z = 65.8 }, -- placeholder, east of Roadworks
            },
        },
    },
}
