-- Garages and the impound lot. Every point was stood on in game; cars come out at the point.
ASXGarageConfig = {
    reach = 4.0,       -- how close to the garage point to use it
    parkReach = 15.0,  -- how close the car must be to park it
    impoundFee = 500,  -- charged when the police impound a car
    impoundJobs = { police = true },
    garages = {
        truck_route = { label = "Truck Route Parking", x = -5311.0, y = 3414.9, z = 65.4, heading = 270.0 },
        loading_bay = { label = "Back Alley Parking", x = -5364.0, y = 3456.1, z = 66.8, heading = 180.0 },
        -- A garage with `job` hands out service vehicles (catalog models) to on-duty members only.
        police_garage = { label = "Downtown Patrol Garage", x = -5290.0, y = 3510.0, z = 67.0, heading = 0.0, job = "police", vehicles = { "police", "cruiser" } },
        ems_garage = { label = "EMS Ambulance Garage", x = -5329.7, y = 3437.0, z = 67.0, heading = 0.0, job = "ambulance", vehicles = { "ambulance" } },
    },
    impound = { label = "Roadworks Impound", x = -5281.5, y = 3433.3, z = 65.8, releaseTo = "truck_route" },
}
