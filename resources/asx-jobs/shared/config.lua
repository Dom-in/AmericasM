-- Duty permissions and the delivery route. Every stop was stood on in game.
ASXJobsConfig = {
    -- Granted while on duty, removed when off duty or leaving.
    dutyPermissions = {
        ambulance = { "medical.revive" },
    },
    delivery = {
        pay = 120,
        reach = 6.0,
        maxSpeed = 45.0, -- metres per second; faster arrivals are not paid
        stops = {
            { label = "Downtown 24/7 Market", x = -5348.0, y = 3505.0, z = 66.8 },
            { label = "Westside Sporting Goods", x = -5294.6, y = 3496.5, z = 65.8 },
            { label = "Alpha Gas Station", x = -5285.5, y = 3507.0, z = 65.7 },
            { label = "Harbor Medical", x = -5329.7, y = 3437.0, z = 67.0 },
        },
    },
}
