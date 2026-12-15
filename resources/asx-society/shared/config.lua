-- Companies. Payday pays on-duty workers from their company account; the unemployed get a small
-- benefit that nobody pays for.
ASXSocietyConfig = {
    paydayMinutes = 15,
    benefitJob = "unemployed",
    maxWage = 10000,
    hireReach = 5.0,
    storage = { slots = 60, weight = 400000 },
    -- Where staff on duty reach their company storage (the boss can also open it from the boss
    -- menu anywhere). PLACEHOLDERS: both sit a few metres from a surveyed spot (the police
    -- station's armory, the Harbor Medical desk) and were not stood on in game. Move each by
    -- editing its line.
    stashes = {
        police = { label = "Police locker", x = -5293.5, y = 3512.5, z = 67.0, reach = 2.5 },
        ambulance = { label = "EMS supply room", x = -5329.7, y = 3443.0, z = 67.0, reach = 2.5 },
    },
}
