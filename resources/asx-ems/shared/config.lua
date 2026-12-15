-- EMS settings. Downed state, distress calls, /revive and hospital respawn come from
-- americasm-death-respawn; this adds treatment by medics, bills and the hospital check-in.
ASXEmsConfig = {
    jobs = { ambulance = true },  -- jobs whose on-duty members are medics
    reach = 3.0,                  -- metres to the patient
    fullHealth = 200,             -- health after treatment (the platform's maximum)
    reviveFee = 500,              -- billed to the patient into the company account
    healFee = 150,
    -- Hospital check-in: heals for a fee paid from the bank into the EMS company account. Only
    -- open while fewer than checkinWhenMedicsBelow medics are on duty.
    checkin = {
        label = "Harbor Medical check-in",
        x = -5329.7, y = 3437.0, z = 67.0,  -- the verified hospital spot
        reach = 4.0,
        fee = 1000,
        checkinWhenMedicsBelow = 1,
    },
}
