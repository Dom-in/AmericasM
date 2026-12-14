-- Offline tests for `americasm-map-markers`:
--   1. Config validation rejects bad entries with clear log lines
--   2. Join sync + native blip / radius / 3D ground marker (lib.points) proximity lifecycle
--   3. Server exports (addMarker, updateMarker, removeMarker, getMarkers) + client deltas
--   4. ACE-gated /marker add / list / remove commands
--   5. Optional ASX job filter (ignored when ASX absent, enforced when ASX events active)
--   6. Database persistence round-trip (`americasm_map_markers`)
--   7. `onResourceStop` cleans up every blip and point with zero leaks
--   8. Leaves 50 markers loaded for `americasm-cli test --profile` idle-tick measurement

local RES = "americasm-map-markers"

local function findById(list, id)
    for i = 1, #list do
        if list[i].id == id then
            return list[i]
        end
    end
    return nil
end

-- ============================================================================
-- 1. Config validation rejects bad entries with clear error messages
-- ============================================================================
local valReport = Test.callServerExport(RES, "validateConfigList", {
    {
        id = "good_one",
        label = "  Clean\n\tLabel  ",
        coords = { x = 10.0, y = 20.0, z = 30.0 },
        sprite = 50,
        colour = 3,
    },
    { id = "good_one", label = "Duplicate ID", coords = { x = 1, y = 2, z = 3 } },
    { id = "", label = "Empty ID", coords = { x = 1, y = 2, z = 3 } },
    { id = "bad_label_long", label = string.rep("A", 65), coords = { x = 1, y = 2, z = 3 } },
    { id = "bad_label_ctrl", label = "\n\t\r", coords = { x = 1, y = 2, z = 3 } },
    { id = "bad_coords_nan", label = "NaN", coords = { x = 0 / 0, y = 0, z = 0 } },
    { id = "bad_coords_oob", label = "OOB", coords = { x = 25000, y = 0, z = 0 } },
    { id = "bad_sprite_hi", label = "Sprite", coords = { x = 1, y = 2, z = 3 }, sprite = 9999 },
    { id = "bad_sprite_frac", label = "SpriteFrac", coords = { x = 1, y = 2, z = 3 }, sprite = 12.5 },
    { id = "bad_colour", label = "Colour", coords = { x = 1, y = 2, z = 3 }, colour = 99 },
    { id = "bad_scale", label = "Scale", coords = { x = 1, y = 2, z = 3 }, scale = 0.0 },
    { id = "bad_sr", label = "ShortRange", coords = { x = 1, y = 2, z = 3 }, short_range = "yes" },
    { id = "bad_radius", label = "Radius", coords = { x = 1, y = 2, z = 3 }, radius = -5.0 },
    { id = "bad_marker", label = "Marker3D", coords = { x = 1, y = 2, z = 3 }, marker = { type = 99 } },
    { id = "bad_marker_dist", label = "MarkerDist", coords = { x = 1, y = 2, z = 3 }, marker = { draw_distance = 0 } },
})
Test.assertEq(#valReport.valid, 1, "only the single valid config entry should pass")
Test.assertEq(valReport.valid[1].label, "CleanLabel", "control chars stripped and label trimmed")
Test.assertEq(#valReport.errors, 14, "every malformed config entry must be reported")
for i = 1, #valReport.errors do
    Test.assert(type(valReport.errors[i]) == "string" and #valReport.errors[i] > 10, "clear log line for error #" .. i)
end

-- ============================================================================
-- 2. Join sync + native blips + 3D ground marker proximity via lib.points
-- ============================================================================
Test.setLocalPlayerPos(0.0, 0.0, 0.0)
Test.connectPlayer(1, "Owner", "cta:0102030405060708")
Test.advanceTicks(4, 50)

local initialServer = Test.callServerExport(RES, "getMarkers")
Test.assertEq(#initialServer, 3, "three default config markers loaded on server")
Test.assertEq(Test.callClientExport(RES, "getActiveMarkerCount"), 3, "client synced all three config markers on join")

local garage = Test.callClientExport(RES, "getRenderedMarker", "harbor_garage")
Test.assert(type(garage) == "table", "harbor_garage rendered on client")
Test.assert(garage.blipExists == true, "harbor_garage native blip exists")
Test.assertEq(garage.sprite, 50, "harbor_garage sprite matches")
Test.assertEq(garage.colour, 3, "harbor_garage colour matches")
Test.assertEq(garage.hasPoint, true, "harbor_garage registered lib.points proximity point")
Test.assertEq(garage.inRange, false, "harbor_garage 3D marker inactive while far away")
Test.assertEq(garage.worldMarker, nil, "no world marker handle allocated outside draw_distance")

local market = Test.callClientExport(RES, "getRenderedMarker", "harbor_corner_market")
Test.assert(type(market) == "table" and market.radiusBlipExists == true, "radius blip created for market")

-- Move inside harbor_garage draw_distance (25.0 m)
Test.setLocalPlayerPos(-5284.2, 3466.2, 65.9)
Test.advanceTicks(4, 50)
local garageNear = Test.callClientExport(RES, "getRenderedMarker", "harbor_garage")
Test.assertEq(garageNear.inRange, true, "lib.points onEnter fired inside draw_distance")
Test.assert(type(garageNear.worldMarker) == "number" and garageNear.worldMarker > 0, "3D world marker active inside draw_distance")

-- Move outside draw_distance and confirm cleanup
Test.setLocalPlayerPos(-5000.0, 3466.2, 65.9)
Test.advanceTicks(4, 50)
local garageFar = Test.callClientExport(RES, "getRenderedMarker", "harbor_garage")
Test.assertEq(garageFar.inRange, false, "lib.points onExit fired outside draw_distance")
Test.assertEq(garageFar.worldMarker, nil, "3D world marker removed after exiting draw_distance")

-- ============================================================================
-- 3. Server exports (addMarker, updateMarker, removeMarker) + client deltas
-- ============================================================================
local badId = Test.callServerExport(RES, "addMarker", {
    label = string.rep("x", 65),
    coords = { x = 1, y = 2, z = 3 },
})
Test.assertEq(badId, nil, "oversized label rejected by addMarker")

local badSpriteId = Test.callServerExport(RES, "addMarker", {
    label = "Bad Sprite",
    coords = { x = 1, y = 2, z = 3 },
    sprite = 5000,
})
Test.assertEq(badSpriteId, nil, "out-of-range sprite rejected")

local badColourId = Test.callServerExport(RES, "addMarker", {
    label = "Bad Colour",
    coords = { x = 1, y = 2, z = 3 },
    colour = 86,
})
Test.assertEq(badColourId, nil, "out-of-range colour rejected")

local addedId = Test.callServerExport(RES, "addMarker", {
    id = "delta_test",
    label = "Depot\r\n North\t",
    coords = { x = -5300.0, y = 3450.0, z = 66.0 },
    sprite = 108,
    colour = 2,
    scale = 1.1,
    short_range = false,
})
Test.assertEq(addedId, "delta_test", "addMarker accepted valid runtime marker")
Test.advanceTicks(2, 50)

local dupId = Test.callServerExport(RES, "addMarker", {
    id = "delta_test",
    label = "Duplicate",
    coords = { x = 0, y = 0, z = 0 },
})
Test.assertEq(dupId, nil, "duplicate id rejected by addMarker")

local renderedAdded = Test.callClientExport(RES, "getRenderedMarker", "delta_test")
Test.assert(type(renderedAdded) == "table" and renderedAdded.blipExists == true, "client received add delta")
Test.assertEq(renderedAdded.label, "Depot North", "control characters stripped from runtime marker label")
Test.assertEq(renderedAdded.short_range, false, "short_range preserved")

local badUpd = Test.callServerExport(RES, "updateMarker", "delta_test", { colour = 999 })
Test.assertEq(badUpd, false, "invalid updateMarker rejected without mutating marker")

local okUpd = Test.callServerExport(RES, "updateMarker", "delta_test", {
    label = "Depot Updated",
    sprite = 446,
    colour = 5,
    radius = 35.0,
})
Test.assertEq(okUpd, true, "updateMarker succeeded")
Test.advanceTicks(2, 50)

local renderedUpdated = Test.callClientExport(RES, "getRenderedMarker", "delta_test")
Test.assertEq(renderedUpdated.label, "Depot Updated", "client applied label update delta")
Test.assertEq(renderedUpdated.sprite, 446, "client applied sprite update delta")
Test.assertEq(renderedUpdated.colour, 5, "client applied colour update delta")
Test.assertEq(renderedUpdated.radiusBlipExists, true, "client created radius blip on update delta")

local okRem = Test.callServerExport(RES, "removeMarker", "delta_test")
Test.assertEq(okRem, true, "removeMarker succeeded")
Test.advanceTicks(2, 50)
Test.assertEq(Test.callClientExport(RES, "getRenderedMarker", "delta_test"), nil, "client removed marker on remove delta")

-- ============================================================================
-- 4. ACE-gated /marker admin command
-- ============================================================================
Test.setLocalPlayerPos(-5310.0, 3480.0, 66.5)
Test.advanceTicks(1, 50)

local denied = Test.callServerExport(RES, "runMarkerCommand", 1, { "add", "Blocked Spot", "50", "3" })
Test.assert(type(denied) == "table" and denied.ok == false, "unprivileged player denied /marker add")
Test.assertEq(denied.reason, "ace_denied", "denial reason is ace_denied")

Test.grantAce("identifier.cta:0102030405060708", "command.marker", true)
local cmdRes = Test.callServerExport(RES, "runMarkerCommand", 1, { "add", "Admin", "Waypoint", "8", "1" })
Test.assert(type(cmdRes) == "table" and cmdRes.ok == true, "authorized admin allowed /marker add")
local cmdMarkerId = cmdRes.value
Test.assert(type(cmdMarkerId) == "string" and #cmdMarkerId > 0, "/marker add returned created marker id")
Test.advanceTicks(2, 50)

local cmdRendered = Test.callClientExport(RES, "getRenderedMarker", cmdMarkerId)
Test.assert(type(cmdRendered) == "table" and cmdRendered.blipExists == true, "/marker add synced blip to client")
Test.assertEq(cmdRendered.label, "Admin Waypoint", "multi-word label parsed cleanly")
Test.assertEq(cmdRendered.sprite, 8, "sprite parsed from /marker add")
Test.assertEq(cmdRendered.colour, 1, "colour parsed from /marker add")

local listRes = Test.callServerExport(RES, "runMarkerCommand", 1, { "list" })
Test.assert(type(listRes) == "table" and listRes.ok == true, "/marker list succeeded for admin")

local remCmdRes = Test.callServerExport(RES, "runMarkerCommand", 1, { "remove", cmdMarkerId })
Test.assert(type(remCmdRes) == "table" and remCmdRes.ok == true, "/marker remove succeeded for admin")
Test.advanceTicks(2, 50)
Test.assertEq(Test.callClientExport(RES, "getRenderedMarker", cmdMarkerId), nil, "/marker remove deleted client blip")

-- ============================================================================
-- 5. Job filter (ignored when ASX absent, enforced when ASX is active)
-- ============================================================================
Test.callServerExport(RES, "addMarker", {
    id = "job_police_only",
    label = "Police Armory",
    coords = { x = -5320.0, y = 3490.0, z = 66.8 },
    sprite = 110,
    colour = 3,
    job = "police",
})
Test.callServerExport(RES, "addMarker", {
    id = "job_ems_only",
    label = "EMS Dispatch",
    coords = { x = -5330.0, y = 3495.0, z = 66.8 },
    sprite = 61,
    colour = 1,
    job = "ems",
})
Test.advanceTicks(2, 50)

-- Before ASX is active, job filter is ignored so both markers show.
Test.assert(Test.callClientExport(RES, "getRenderedMarker", "job_police_only") ~= nil, "job marker shown when ASX is not running")
Test.assert(Test.callClientExport(RES, "getRenderedMarker", "job_ems_only") ~= nil, "ems marker shown when ASX is not running")

-- ASX loads a police character: police sees police_only, not ems_only.
Test.triggerClientEvent("asx:playerLoaded", { job = { name = "police" } })
Test.advanceTicks(1, 50)
Test.assert(Test.callClientExport(RES, "getRenderedMarker", "job_police_only") ~= nil, "police sees police marker")
Test.assertEq(Test.callClientExport(RES, "getRenderedMarker", "job_ems_only"), nil, "police does not see ems marker")
Test.assert(Test.callClientExport(RES, "getRenderedMarker", "harbor_garage") ~= nil, "public marker stays visible")

-- Switch job to ems: police_only disappears, ems_only appears.
Test.triggerClientEvent("asx:setJob", { name = "ems" })
Test.advanceTicks(1, 50)
Test.assertEq(Test.callClientExport(RES, "getRenderedMarker", "job_police_only"), nil, "ems does not see police marker")
Test.assert(Test.callClientExport(RES, "getRenderedMarker", "job_ems_only") ~= nil, "ems sees ems marker")

-- Logout hides all job-restricted markers while public markers remain.
Test.triggerClientEvent("asx:playerLogout")
Test.advanceTicks(1, 50)
Test.assertEq(Test.callClientExport(RES, "getRenderedMarker", "job_police_only"), nil, "logged-out player does not see police marker")
Test.assertEq(Test.callClientExport(RES, "getRenderedMarker", "job_ems_only"), nil, "logged-out player does not see ems marker")
Test.assert(Test.callClientExport(RES, "getRenderedMarker", "harbor_garage") ~= nil, "public marker remains visible on logout")

Test.callServerExport(RES, "removeMarker", "job_police_only")
Test.callServerExport(RES, "removeMarker", "job_ems_only")
Test.advanceTicks(2, 50)

-- ============================================================================
-- 6. Persistence round-trip through `americasm_map_markers`
-- ============================================================================
local persistId = Test.callServerExport(RES, "addMarker", {
    id = "persist_check",
    label = "Saved Spot",
    coords = { x = -5250.5, y = 3420.25, z = 65.5 },
    sprite = 50,
    colour = 4,
    scale = 1.25,
    short_range = false,
    radius = 40.0,
    job = "mechanic",
    marker = {
        type = 1,
        size = { x = 2.0, y = 2.0, z = 1.5 },
        colour = { r = 10, g = 200, b = 120, a = 210 },
        draw_distance = 30.0,
    },
})
Test.assertEq(persistId, "persist_check", "persisted marker added")
Test.callServerExport(RES, "updateMarker", "persist_check", { label = "Saved Spot V2", colour = 5 })
Test.advanceTicks(4, 50)

-- Reload from config + database to prove full round-trip survival.
Test.callServerExport(RES, "reloadFromStorage")
Test.advanceTicks(2, 50)

local afterReload = Test.callServerExport(RES, "getMarkers")
local persisted = findById(afterReload, "persist_check")
Test.assert(type(persisted) == "table", "runtime marker survived DB reload")
Test.assertEq(persisted.label, "Saved Spot V2", "updated label persisted in DB")
Test.assertEq(persisted.colour, 5, "updated colour persisted in DB")
Test.assertEq(persisted.short_range, false, "short_range persisted in DB")
Test.assertEq(persisted.radius, 40.0, "radius persisted in DB")
Test.assertEq(persisted.job, "mechanic", "job persisted in DB")
Test.assert(type(persisted.marker) == "table" and persisted.marker.draw_distance == 30.0, "3D marker config persisted in DB")
Test.assertEq(persisted.marker.colour.g, 200, "3D marker RGBA colour persisted in DB")

-- Delete and reload again: row must be gone.
Test.callServerExport(RES, "removeMarker", "persist_check")
Test.advanceTicks(2, 50)
Test.callServerExport(RES, "reloadFromStorage")
Test.advanceTicks(2, 50)
Test.assertEq(findById(Test.callServerExport(RES, "getMarkers"), "persist_check"), nil, "deleted runtime marker stays deleted after reload")

-- ============================================================================
-- 7. `onResourceStop` cleans up every blip, point, and world marker
-- ============================================================================
Test.setLocalPlayerPos(-5284.2, 3466.2, 65.9)
Test.advanceTicks(4, 50)
Test.assert(#Test.callClientExport(RES, "getActiveBlipHandles") >= 4, "blips active before onResourceStop")

Test.triggerClientEvent("onResourceStop", RES)
Test.advanceTicks(1, 50)
Test.assertEq(Test.callClientExport(RES, "getActiveMarkerCount"), 0, "onResourceStop cleared all rendered markers")
Test.assertEq(#Test.callClientExport(RES, "getActiveBlipHandles"), 0, "onResourceStop removed every blip handle")

-- ============================================================================
-- 8. Populate 50 markers for idle-tick profiling (`americasm-cli test --profile`)
-- ============================================================================
Test.setLocalPlayerPos(0.0, 0.0, 0.0)
Test.callServerExport(RES, "reloadFromStorage")
Test.advanceTicks(2, 50)

for i = 1, 47 do
    local id = Test.callServerExport(RES, "addMarker", {
        id = string.format("bench_%02d", i),
        label = string.format("Bench Marker %02d", i),
        coords = { x = 1000.0 + i * 40.0, y = 1000.0, z = 50.0 },
        sprite = 50,
        colour = 3,
        marker = {
            type = 1,
            size = { x = 1.5, y = 1.5, z = 1.0 },
            colour = { r = 93, g = 182, b = 229, a = 180 },
            draw_distance = 25.0,
        },
    })
    Test.assert(type(id) == "string", "bench marker " .. i .. " created")
end
-- Flush queued DB writes across ticks so the profiler measures pure idle ticks with 50 markers live.
Test.advanceTicks(15, 50)
Test.assertEq(#Test.callServerExport(RES, "getMarkers"), 50, "50 markers active on server for idle profiling")
Test.assertEq(Test.callClientExport(RES, "getActiveMarkerCount"), 50, "50 markers active on client for idle profiling")

-- Verify chunked full resync works cleanly for all 50 markers without duplicates.
Test.callServerExport(RES, "reloadFromStorage")
Test.advanceTicks(4, 50)
Test.assertEq(Test.callClientExport(RES, "getActiveMarkerCount"), 50, "chunked resync restored all 50 markers with zero duplicates")
