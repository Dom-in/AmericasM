-- Vehicles that can be owned. Hashes are the game's model hashes.
ASXVehicles = {
    sultan = { hash = "0x17E47FD641C94862", label = "Karin Sultan", class = "Sedan", seats = 4, price = 18000 },
    buffalo = { hash = "0x4A107770FE63D53A", label = "Bravado Buffalo", class = "Muscle", seats = 4, price = 26000 },
    granger = { hash = "0xEAA63C6E490A96D5", label = "Declasse Granger 3600LX", class = "SUV", seats = 4, price = 32000 },
    dominator = { hash = "0x72D7BF7ED381CA0C", label = "Vapid Dominator GT", class = "Muscle", seats = 2, price = 41000 },
    comet = { hash = "0xF061C09618DF81F2", label = "Pfister Comet S2", class = "Sports", seats = 2, price = 68000 },
    sanchez = { hash = "0x10D323D555AC74DB", label = "Maibatsu Sanchez", class = "Motorcycle", seats = 2, price = 7500 },
    cheetah = { hash = "0xA7F6AF9F0637077C", label = "Grotti Cheetah Classic", class = "Sports", seats = 2, price = 95000 },
    coquette = { hash = "0x96F79E5E3405B7E9", label = "Invetero Coquette D10", class = "Super", seats = 2, price = 120000 },
    tempesta = { hash = "0xC5DFEB180225A12A", label = "Pegassi Tempesta", class = "Super", seats = 2, price = 145000 },
    infernus = { hash = "0x541613F9417C82BA", label = "Pegassi Infernus Classic", class = "Super", seats = 2, price = 160000 },
    -- Work vehicles: not sold, handed out by jobs.
    police = { hash = "0xBF0A70C52349C98F", label = "Police Cruiser", class = "Emergency", seats = 4, job = "police" },
    cruiser = { hash = "0x006FB8715D528CAE", label = "Police Interceptor", class = "Emergency", seats = 4, job = "police" },
    ambulance = { hash = "0x3B0670BEA7102573", label = "Ambulance", class = "Emergency", seats = 4, job = "ambulance" },
}

-- The dealership stands at a surveyed spot; bought cars are delivered to its garage.
ASXDealerConfig = {
    id = "harbor_motors",
    label = "Harbor Motors",
    x = -5284.2, y = 3466.2, z = 65.9,
    garage = "truck_route",
    reach = 4.0,
    keyReach = 8.0,
}
