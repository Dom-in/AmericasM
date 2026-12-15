-- Mechanics. Health runs 0-1000 for engine and body; dirt 0-15.
ASXMechanicConfig = {
    jobs = { mechanic = true }, -- jobs whose on-duty members repair, clean and inspect
    reach = 4.0,                -- metres from the player to the car
    repairItem = "repairkit",   -- a mechanic's full repair uses one
    -- Anyone can use a repair kit to get a broken engine running again, up to this engine health.
    kitEngineHealth = 650,
}
