-- Police settings. Officers act on the nearest player within reach; the server checks each step.
ASXPoliceConfig = {
    jobs = { police = true },   -- jobs whose on-duty members count as police
    reach = 2.5,                -- metres to the person you cuff, search, fine or jail
    maxFine = 25000,
    maxJailMinutes = 60,
    -- Holding cell and where people walk out when their time is up. Both are verified spots near
    -- Harbor Plaza; a server with a real station should move them there.
    jail = { x = -5364.0, y = 3456.1, z = 66.8, radius = 12.0 },
    release = { x = -5351.0, y = 3492.5, z = 66.8 },
    -- Dispatch calls: who may send which kind, and how long the map pin stays.
    callCooldownSeconds = 30,
    pinSeconds = 90,
    mdtResults = 10,
    seatReach = 5.0,            -- metres from the officer to the car for /seat and /unseat
    prisonerSeats = { 1, 2, 0 }, -- rear seats first, then the front passenger seat
    shotsCooldownSeconds = 60,  -- one shots-fired call per shooter in this time
}
