-- Garages and the impound lot. Every point was stood on in game; cars come out at the point.
ASXGarageConfig = {
    reach = 4.0,       -- how close to the garage point to use it
    parkReach = 15.0,  -- how close the car must be to park it
    impoundFee = 500,  -- charged when the police impound a car
    impoundJobs = { police = true },
    garages = {
        truck_route = { label = "Truck Route Parking", x = -5311.0, y = 3414.9, z = 65.4, heading = 270.0 },
        loading_bay = { label = "Back Alley Parking", x = -5364.0, y = 3456.1, z = 66.8, heading = 180.0 },
    },
    impound = { label = "Roadworks Impound", x = -5281.5, y = 3433.3, z = 65.8, releaseTo = "truck_route" },
}
