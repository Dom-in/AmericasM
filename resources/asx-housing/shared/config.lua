-- Homes. A building has one surveyed entrance and several units; each unit has its own storage.
ASXHousingConfig = {
    reach = 4.0,
    sellBack = 0.6, -- share of the price returned when selling
    maxHomes = 2,
    buildings = {
        harbor_plaza = {
            label = "Harbor Plaza Apartments",
            x = -5351.0, y = 3492.5, z = 66.8,
            units = {
                { id = "hp_101", label = "Apartment 101", price = 45000, slots = 40, weight = 200000 },
                { id = "hp_102", label = "Apartment 102", price = 45000, slots = 40, weight = 200000 },
                { id = "hp_201", label = "Apartment 201", price = 60000, slots = 50, weight = 300000 },
                { id = "hp_301", label = "Penthouse", price = 150000, slots = 80, weight = 600000 },
            },
        },
    },
}
