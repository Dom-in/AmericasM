-- Duty permissions and route jobs. Every stop was stood on in game.
ASXJobsConfig = {
    -- Granted while on duty, removed when off duty or leaving.
    dutyPermissions = {
        ambulance = { "medical.revive" },
    },
    -- Route jobs: drive to one stop after another and get paid at each. The command starts and
    -- stops a shift; one shift at a time. pay is per stop, plus perMetre times the straight
    -- distance from the last stop. job = only that job on duty; vehicle = must arrive in a car.
    routes = {
        delivery = {
            label = "Deliveries", command = "deliveries", pay = 120,
            reach = 6.0,
            maxSpeed = 45.0, -- metres per second; faster arrivals are not paid
            stops = {
                { label = "Downtown 24/7 Market", x = -5348.0, y = 3505.0, z = 66.8 },
                { label = "Westside Sporting Goods", x = -5294.6, y = 3496.5, z = 65.8 },
                { label = "Alpha Gas Station", x = -5285.5, y = 3507.0, z = 65.7 },
                { label = "Harbor Medical", x = -5329.7, y = 3437.0, z = 67.0 },
            },
        },
        trucking = {
            label = "Trucking", command = "trucking", pay = 150, perMetre = 1.5, vehicle = true,
            reach = 10.0,
            maxSpeed = 45.0,
            stops = {
                { label = "Truck Route", x = -5311.0, y = 3414.9, z = 65.2 },
                { label = "Back Alley Loading Bay", x = -5364.0, y = 3456.1, z = 66.8 },
                { label = "Harbor Roadside Lot", x = -5284.2, y = 3466.2, z = 65.9 },
                { label = "Roadworks", x = -5281.5, y = 3433.3, z = 65.8 },
            },
        },
        taxi = {
            label = "Taxi fares", command = "fares", job = "taxi", pay = 40, perMetre = 2.0, vehicle = true,
            reach = 8.0,
            maxSpeed = 45.0,
            stops = {
                { label = "Harbor Plaza", x = -5351.0, y = 3492.5, z = 66.8 },
                { label = "Harbor Medical", x = -5329.7, y = 3437.0, z = 67.0 },
                { label = "Alpha Gas Station", x = -5285.5, y = 3507.0, z = 65.7 },
                { label = "Harbor Roadside Lot", x = -5284.2, y = 3466.2, z = 65.9 },
            },
        },
    },
    -- Taxi meter: server-computed fare shown to the driver and passengers in the same vehicle.
    -- Base fare and distance rate come from routes.taxi (pay and perMetre) by default.
    taxiMeter = {
        job = "taxi",
        perSecond = 0.5,       -- dollars per running second ($30/min); paused time is not charged
        maxStepSpeed = 55.0,   -- metres per second; larger jumps between samples are ignored
        minMove = 0.25,        -- ignore position jitter below this distance (metres)
        tickMs = 1000,         -- server sampling and display sync interval (ms)
        passengerReach = 6.0,  -- metres: passengers in the same vehicle stay within this distance
        maxFare = 50000,       -- maximum fare on a single metered trip
        command = "taximeter", -- /taximeter [start|pause|resume|reset|stop] (alias: /meter)
        key = "F5",            -- default keybind for drivers to toggle meter controls
    },
}
