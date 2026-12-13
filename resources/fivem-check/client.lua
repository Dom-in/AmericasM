-- Draws two markers 3 m in front of the player for about 10 seconds, FiveM style
-- (DrawMarker every frame). Guarded so repeated triggers cannot stack concurrent loops.
local markersActive = false

RegisterNetEvent('fivem-check:markers')
AddEventHandler('fivem-check:markers', function()
    if markersActive then
        return
    end
    markersActive = true
    CreateThread(function()
        local ped = PlayerPedId()
        local c = GetEntityCoords(ped)
        local h = math.rad(GetEntityHeading(ped))
        local x, y, z = c.x - math.sin(h) * 3.0, c.y + math.cos(h) * 3.0, c.z
        for _ = 1, 600 do
            DrawMarker(1, x, y, z - 1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 1.5, 1.5, 1.0, 255, 200, 0, 180, false, false, 2, false, nil, nil, false)
            DrawMarker(2, x, y, z + 1.2, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.5, 0.5, 0.5, 0, 160, 255, 220, false, false, 2, false, nil, nil, false)
            Wait(0)
        end
        markersActive = false
        print('[fivem-check] markers done')
    end)
end)

-- /fivemlook: restricted diagnostic clothing change.
RegisterCommand('fivemlook', function()
    SetPedComponentVariation(PlayerPedId(), 11, 5, 0, 0)
    SetPedComponentVariation(PlayerPedId(), 4, 2, 0, 0)
    print('[fivem-check] client look change sent (top 5, pants 2)')
end, true)
