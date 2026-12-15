-- Custom map markers configured by the server owner.
-- Edit the list below and restart `americasm-map-markers` to apply changes.
-- Runtime markers created via `/marker add` or the server `addMarker` export are stored
-- in the database (`americasm_map_markers`) and merged automatically with this list.
--
-- Supported fields per entry:
--   id          (string, required, unique, 1..64 chars, letters/digits/_/-/./:)
--   label       (string, required, 1..64 chars, shown on pause map and minimap)
--   coords      ({ x = number, y = number, z = number }, required, finite within +/-20000)
--   sprite      (integer, optional, default 1, range 0..1000)
--   colour      (integer, optional, default 0, palette id 0..85)
--   scale       (number,  optional, default 0.9, range 0.05..10.0)
--   short_range (boolean, optional, default true)
--   radius      (number,  optional, positive metres <= 10000 for an area radius blip)
--   job         (string,  optional, only shown to players with this ASX job when ASX is running)
--   marker      (table,   optional, 3D ground marker drawn only within draw_distance):
--               {
--                   type = 1,                                      -- integer 0..43
--                   size = { x = 1.5, y = 1.5, z = 1.0 },          -- or a single number
--                   colour = { r = 93, g = 182, b = 229, a = 180 },-- RGBA 0..255
--                   draw_distance = 25.0,                          -- metres, default 25.0
--               }

MapMarkersConfig = {
    markers = {
        {
            id = "harbor_garage",
            label = "Harbor Garage",
            coords = { x = -5284.2, y = 3466.2, z = 65.9 },
            sprite = 50,
            colour = 3,
            scale = 0.9,
            short_range = true,
            marker = {
                type = 1,
                size = { x = 1.5, y = 1.5, z = 1.0 },
                colour = { r = 93, g = 182, b = 229, a = 180 },
                draw_distance = 25.0,
            },
        },
        {
            id = "alpha_gas_station",
            label = "Alpha Gas Station",
            coords = { x = -5285.5, y = 3507.0, z = 65.7 },
            sprite = 361,
            colour = 5,
            scale = 0.9,
            short_range = true,
        },
        {
            id = "harbor_corner_market",
            label = "Harbor Corner Market",
            coords = { x = -5329.7, y = 3437.0, z = 67.0 },
            sprite = 52,
            colour = 2,
            scale = 0.9,
            short_range = true,
            radius = 20.0,
        },
    },
}
