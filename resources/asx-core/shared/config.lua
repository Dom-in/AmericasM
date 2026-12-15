-- asx-core configuration. Server owners edit this file; everything else reads it.

ASXConfig = {
    -- Character slots per player identity (1..8). A row in asx_users can raise or lower it per user.
    maxSlots = 4,

    -- What a new character starts with.
    startingMoney = { cash = 500, bank = 5000, black_money = 0 },
    startingJob = "unemployed",
    startingMetadata = {
        hunger = 100,
        thirst = 100,
        stress = 0,
        dead = false,
        jailed = 0,
        licenses = {},
    },
    -- Hunger and thirst fall by these points every decayIntervalSeconds (0..100, floored at 0).
    -- A rate of 0 turns that need off. Stress is not decayed.
    decayIntervalSeconds = 60,
    hungerDecay = 1,
    thirstDecay = 2,
    -- Pockets created with every character (asx-inventory reads these limits).
    pockets = { slots = 40, weight = 30000 },

    -- Money bounds. Balances also have database CHECK limits of 0..10^12.
    maxAmountPerCall = 1000000000,

    -- Position, metadata and playtime are saved on this interval and on drop, logout and stop.
    flushIntervalSeconds = 60,

    -- Named places for "last seen at" on the character cards: the nearest within placeRadius
    -- metres of where the character was saved. Every spot was stood on in game.
    placeRadius = 60,
    places = {
        { label = "Harbor Plaza", x = -5351.0, y = 3492.5, z = 66.8 },
        { label = "Harbor Medical", x = -5329.7, y = 3437.0, z = 67.0 },
        { label = "Alpha Gas", x = -5285.5, y = 3507.0, z = 65.7 },
        { label = "the Roadside Lot", x = -5284.2, y = 3466.2, z = 65.9 },
        { label = "the Back Alley", x = -5364.0, y = 3456.1, z = 66.8 },
        { label = "the Roadworks", x = -5281.5, y = 3433.3, z = 65.8 },
        { label = "the Truck Route", x = -5311.0, y = 3414.9, z = 65.2 },
        { label = "the Market", x = -5348.0, y = 3505.0, z = 66.8 },
        { label = "Westside Sporting", x = -5294.6, y = 3496.5, z = 65.8 },
    },

    -- Routing bucket of a player choosing a character is selectionBucketBase + their id.
    selectionBucketBase = 20000,

    -- Resources besides asx-* that may call money, job and metadata exports.
    trustedResources = {},

    -- Platform permission group -> ASX group. Anything not listed is "user".
    groupMap = { owner = "superadmin", admin = "admin", mod = "mod" },
    -- Rank order for HasGroup: a group includes every group below it.
    groupRanks = { user = 0, mod = 1, admin = 2, superadmin = 3 },

    -- Names a character may not use (checked as whole words, case-insensitive).
    blockedNameWords = { "admin", "staff", "moderator", "owner", "fuck", "shit", "cunt", "bitch" },

    -- Jobs seeded into asx_jobs / asx_job_grades on start. Grades count from 0.
    jobs = {
        unemployed = {
            label = "Unemployed",
            grades = { [0] = { name = "unemployed", label = "Unemployed", salary = 50 } },
        },
        police = {
            label = "Police",
            kind = "leo",
            whitelisted = true,
            grades = {
                [0] = { name = "cadet", label = "Cadet", salary = 400 },
                [1] = { name = "officer", label = "Officer", salary = 550 },
                [2] = { name = "sergeant", label = "Sergeant", salary = 700 },
                [3] = { name = "lieutenant", label = "Lieutenant", salary = 850 },
                [4] = { name = "chief", label = "Chief", salary = 1000, isBoss = true },
            },
        },
        ambulance = {
            label = "EMS",
            kind = "ems",
            whitelisted = true,
            grades = {
                [0] = { name = "trainee", label = "Trainee", salary = 400 },
                [1] = { name = "paramedic", label = "Paramedic", salary = 550 },
                [2] = { name = "doctor", label = "Doctor", salary = 750 },
                [3] = { name = "chief", label = "Chief of Medicine", salary = 950, isBoss = true },
            },
        },
        mechanic = {
            label = "Mechanic",
            kind = "mechanic",
            grades = {
                [0] = { name = "apprentice", label = "Apprentice", salary = 300 },
                [1] = { name = "mechanic", label = "Mechanic", salary = 450 },
                [2] = { name = "owner", label = "Shop Owner", salary = 650, isBoss = true },
            },
        },
        taxi = {
            label = "Taxi",
            grades = {
                [0] = { name = "driver", label = "Driver", salary = 200 },
                [1] = { name = "owner", label = "Dispatcher", salary = 350, isBoss = true },
            },
        },
    },
}
