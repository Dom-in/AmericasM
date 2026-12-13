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

-- Controls, FiveM style: E (38) prints once per press; holding Q (44) blocks cover for the
-- game while it is held (the script still sees Q through IsDisabledControlPressed).
CreateThread(function()
    local blocking = false
    while true do
        if IsControlJustPressed(0, 38) then
            print('[fivem-check] E pressed')
        end
        if IsDisabledControlPressed(0, 44) then
            DisableControlAction(0, 44, true)
            if not blocking then
                blocking = true
                print('[fivem-check] Q held: cover blocked')
            end
        elseif blocking then
            blocking = false
            print('[fivem-check] Q released: cover back')
        end
        if IsControlJustPressed(0, 47) then
            local c = GetEntityCoords(PlayerPedId())
            print(('[fivem-check] G: %.1f m from the origin, heading to it %.0f, frame time %.3f s, timer %d'):format(
                GetDistanceBetweenCoords(c.x, c.y, c.z, 0.0, 0.0, c.z, false),
                GetHeadingFromVector_2d(-c.x, -c.y), GetFrameTime(), GetGameTimer()))
        end
        Wait(0)
    end
end)

-- /fivemblips: styled blips around the player, FiveM style, to check on the pause map and
-- minimap. North: a blue garage named by the text command. East: a red gun shop, short range
-- and a little see-through. West: a green shop with a route (kept only: no GPS line yet).
-- South: a 60 m yellow area. On you: a blip that follows you. `/fivemblips clear` removes them.
local checkBlips = {}

RegisterCommand('fivemblips', function(_, args)
    for _, b in ipairs(checkBlips) do
        RemoveBlip(b)
    end
    checkBlips = {}
    if args[1] == 'clear' then
        print('[fivem-check] blips removed')
        return
    end
    local c = GetEntityCoords(PlayerPedId())

    local garage = AddBlipForCoord(c.x, c.y + 60.0, c.z)
    SetBlipSprite(garage, 50)
    SetBlipColour(garage, 3)
    SetBlipScale(garage, 1.2)
    BeginTextCommandSetBlipName('STRING')
    AddTextComponentString('fivem-check garage')
    EndTextCommandSetBlipName(garage)

    local gun = AddBlipForCoord(c.x + 60.0, c.y, c.z)
    SetBlipSprite(gun, 110)
    SetBlipColour(gun, 1)
    SetBlipAsShortRange(gun, true)
    SetBlipAlpha(gun, 180)
    BeginTextCommandSetBlipName('STRING')
    AddTextComponentSubstringPlayerName('fivem-check gun shop (short range)')
    EndTextCommandSetBlipName(gun)

    local shop = AddBlipForCoord(c.x - 60.0, c.y, c.z)
    SetBlipSprite(shop, 52)
    SetBlipColour(shop, 2)
    SetBlipRoute(shop, true)
    SetBlipRouteColour(shop, 2)
    BeginTextCommandSetBlipName('STRING')
    AddTextComponentString('fivem-check shop (route)')
    EndTextCommandSetBlipName(shop)

    local area = AddBlipForRadius(c.x, c.y - 120.0, c.z, 60.0)
    SetBlipColour(area, 5)
    SetBlipAlpha(area, 128)

    local me = AddBlipForEntity(PlayerPedId())
    SetBlipSprite(me, 280)
    SetBlipColour(me, 27)

    checkBlips = { garage, gun, shop, area, me }
    local g = GetBlipCoords(garage)
    print(('[fivem-check] blips %d %d %d %d %d; garage at %.0f %.0f, sprite %d, exists %s'):format(
        garage, gun, shop, area, me, g.x, g.y, GetBlipSprite(garage), tostring(DoesBlipExist(garage))))
end, false)
