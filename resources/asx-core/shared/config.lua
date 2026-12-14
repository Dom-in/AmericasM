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
    -- Pockets created with every character (asx-inventory reads these limits).
    pockets = { slots = 40, weight = 30000 },

    -- Money bounds. Balances also have database CHECK limits of 0..10^12.
    maxAmountPerCall = 1000000000,

    -- Position, metadata and playtime are saved on this interval and on drop, logout and stop.
    flushIntervalSeconds = 60,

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
