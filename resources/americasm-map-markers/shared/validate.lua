-- Shared validation, sanitization, and deep-copy helpers for `americasm-map-markers`.

MapMarkersValidate = {
    COORD_MAX_ABS = 20000.0,
    SPRITE_MIN = 0,
    SPRITE_MAX = 1000,
    COLOUR_MIN = 0,
    COLOUR_MAX = 85,
    SCALE_MIN = 0.05,
    SCALE_MAX = 10.0,
    DEFAULT_SCALE = 0.9,
    RADIUS_MAX = 10000.0,
    LABEL_MAX_LEN = 64,
    ID_MAX_LEN = 64,
    JOB_MAX_LEN = 64,
    MARKER_TYPE_MIN = 0,
    MARKER_TYPE_MAX = 43,
    DEFAULT_MARKER_TYPE = 1,
    MARKER_SIZE_MAX = 50.0,
    DRAW_DIST_MIN = 1.0,
    DRAW_DIST_MAX = 500.0,
    DEFAULT_DRAW_DISTANCE = 25.0,
}

local floor = math.floor
local huge = math.huge

local function isFiniteNumber(v)
    return type(v) == "number" and v == v and v ~= huge and v ~= -huge
end

local function isFiniteInteger(v)
    return isFiniteNumber(v) and floor(v) == v
end

--- Strips ASCII control characters and trims leading/trailing whitespace.
function MapMarkersValidate.stripControlChars(raw)
    if type(raw) ~= "string" then
        return nil
    end
    local cleaned = string.gsub(raw, "[%c]", "")
    cleaned = string.gsub(cleaned, "^%s+", "")
    cleaned = string.gsub(cleaned, "%s+$", "")
    return cleaned
end

function MapMarkersValidate.validateId(raw)
    if type(raw) ~= "string" then
        return nil, "id must be a string"
    end
    local cleaned = MapMarkersValidate.stripControlChars(raw)
    if cleaned == nil or #cleaned == 0 then
        return nil, "id must not be empty"
    end
    if #cleaned > MapMarkersValidate.ID_MAX_LEN then
        return nil, "id exceeds maximum length of " .. tostring(MapMarkersValidate.ID_MAX_LEN)
    end
    if not string.match(cleaned, "^[%w_%-.:]+$") then
        return nil, "id contains invalid characters (allowed: letters, digits, _, -, ., :)"
    end
    return cleaned, nil
end

function MapMarkersValidate.validateLabel(raw)
    if type(raw) ~= "string" then
        return nil, "label must be a string"
    end
    local cleaned = MapMarkersValidate.stripControlChars(raw)
    if cleaned == nil or #cleaned == 0 then
        return nil, "label must not be empty"
    end
    if #cleaned > MapMarkersValidate.LABEL_MAX_LEN then
        return nil, "label exceeds maximum length of " .. tostring(MapMarkersValidate.LABEL_MAX_LEN)
    end
    return cleaned, nil
end

function MapMarkersValidate.validateCoords(raw)
    if type(raw) ~= "table" then
        return nil, "coords must be a table { x, y, z }"
    end
    local x = raw.x
    local y = raw.y
    local z = raw.z
    local limit = MapMarkersValidate.COORD_MAX_ABS
    if not isFiniteNumber(x) or not isFiniteNumber(y) or not isFiniteNumber(z) then
        return nil, "coords x, y, z must be finite numbers"
    end
    if math.abs(x) > limit or math.abs(y) > limit or math.abs(z) > limit then
        return nil, "coords must be within +/-" .. tostring(limit)
    end
    return { x = x, y = y, z = z }, nil
end

function MapMarkersValidate.validateSprite(raw)
    if raw == nil then
        return 1, nil
    end
    if not isFiniteInteger(raw) then
        return nil, "sprite must be a finite integer"
    end
    if raw < MapMarkersValidate.SPRITE_MIN or raw > MapMarkersValidate.SPRITE_MAX then
        return nil, string.format(
            "sprite must be between %d and %d",
            MapMarkersValidate.SPRITE_MIN,
            MapMarkersValidate.SPRITE_MAX
        )
    end
    return floor(raw), nil
end

function MapMarkersValidate.validateColour(raw)
    if raw == nil then
        return 0, nil
    end
    if not isFiniteInteger(raw) then
        return nil, "colour must be a finite integer"
    end
    if raw < MapMarkersValidate.COLOUR_MIN or raw > MapMarkersValidate.COLOUR_MAX then
        return nil, string.format(
            "colour must be between %d and %d",
            MapMarkersValidate.COLOUR_MIN,
            MapMarkersValidate.COLOUR_MAX
        )
    end
    return floor(raw), nil
end

function MapMarkersValidate.validateScale(raw)
    if raw == nil then
        return MapMarkersValidate.DEFAULT_SCALE, nil
    end
    if not isFiniteNumber(raw) then
        return nil, "scale must be a finite number"
    end
    if raw < MapMarkersValidate.SCALE_MIN or raw > MapMarkersValidate.SCALE_MAX then
        return nil, string.format(
            "scale must be between %.2f and %.1f",
            MapMarkersValidate.SCALE_MIN,
            MapMarkersValidate.SCALE_MAX
        )
    end
    return raw, nil
end

function MapMarkersValidate.validateShortRange(raw)
    if raw == nil then
        return true, nil
    end
    if type(raw) ~= "boolean" then
        return nil, "short_range must be a boolean"
    end
    return raw, nil
end

function MapMarkersValidate.validateRadius(raw)
    if raw == nil then
        return nil, nil
    end
    if not isFiniteNumber(raw) or raw <= 0 or raw > MapMarkersValidate.RADIUS_MAX then
        return nil, string.format(
            "radius must be a finite number in (0, %.1f]",
            MapMarkersValidate.RADIUS_MAX
        )
    end
    return raw, nil
end

function MapMarkersValidate.validateJob(raw)
    if raw == nil then
        return nil, nil
    end
    if type(raw) ~= "string" then
        return nil, "job must be a string"
    end
    local cleaned = MapMarkersValidate.stripControlChars(raw)
    if cleaned == nil or #cleaned == 0 then
        return nil, "job must not be empty"
    end
    if #cleaned > MapMarkersValidate.JOB_MAX_LEN then
        return nil, "job exceeds maximum length of " .. tostring(MapMarkersValidate.JOB_MAX_LEN)
    end
    if not string.match(cleaned, "^[%w_%-]+$") then
        return nil, "job contains invalid characters"
    end
    return string.lower(cleaned), nil
end

local function validateColorChannel(v, name, defaultVal)
    if v == nil then
        return defaultVal, nil
    end
    if not isFiniteInteger(v) or v < 0 or v > 255 then
        return nil, "marker.colour." .. name .. " must be an integer in 0..255"
    end
    return floor(v), nil
end

function MapMarkersValidate.validateMarker3D(raw)
    if raw == nil then
        return nil, nil
    end
    if type(raw) ~= "table" then
        return nil, "marker must be a table"
    end

    local mType = raw.type
    if mType == nil then
        mType = MapMarkersValidate.DEFAULT_MARKER_TYPE
    else
        if not isFiniteInteger(mType) or mType < MapMarkersValidate.MARKER_TYPE_MIN or mType > MapMarkersValidate.MARKER_TYPE_MAX then
            return nil, string.format(
                "marker.type must be an integer in %d..%d",
                MapMarkersValidate.MARKER_TYPE_MIN,
                MapMarkersValidate.MARKER_TYPE_MAX
            )
        end
        mType = floor(mType)
    end

    local sizeOut
    local rawSize = raw.size
    if rawSize == nil then
        sizeOut = { x = 1.5, y = 1.5, z = 1.0 }
    elseif isFiniteNumber(rawSize) then
        if rawSize <= 0 or rawSize > MapMarkersValidate.MARKER_SIZE_MAX then
            return nil, "marker.size must be in (0, 50]"
        end
        sizeOut = { x = rawSize, y = rawSize, z = rawSize }
    elseif type(rawSize) == "table" then
        local sx, sy, sz = rawSize.x, rawSize.y, rawSize.z
        if not isFiniteNumber(sx) or not isFiniteNumber(sy) or not isFiniteNumber(sz) then
            return nil, "marker.size x, y, z must be finite numbers"
        end
        if sx <= 0 or sy <= 0 or sz <= 0
            or sx > MapMarkersValidate.MARKER_SIZE_MAX
            or sy > MapMarkersValidate.MARKER_SIZE_MAX
            or sz > MapMarkersValidate.MARKER_SIZE_MAX
        then
            return nil, "marker.size x, y, z must be in (0, 50]"
        end
        sizeOut = { x = sx, y = sy, z = sz }
    else
        return nil, "marker.size must be a number or table { x, y, z }"
    end

    local rawCol = raw.colour
    if rawCol == nil then
        rawCol = raw.color
    end
    local colOut
    if rawCol == nil then
        colOut = { r = 255, g = 200, b = 0, a = 180 }
    elseif type(rawCol) == "table" then
        local r, errR = validateColorChannel(rawCol.r, "r", 255)
        if errR then return nil, errR end
        local g, errG = validateColorChannel(rawCol.g, "g", 200)
        if errG then return nil, errG end
        local b, errB = validateColorChannel(rawCol.b, "b", 0)
        if errB then return nil, errB end
        local a, errA = validateColorChannel(rawCol.a, "a", 180)
        if errA then return nil, errA end
        colOut = { r = r, g = g, b = b, a = a }
    else
        return nil, "marker.colour must be a table { r, g, b, a }"
    end

    local drawDist = raw.draw_distance
    if drawDist == nil then
        drawDist = MapMarkersValidate.DEFAULT_DRAW_DISTANCE
    else
        if not isFiniteNumber(drawDist)
            or drawDist < MapMarkersValidate.DRAW_DIST_MIN
            or drawDist > MapMarkersValidate.DRAW_DIST_MAX
        then
            return nil, string.format(
                "marker.draw_distance must be a finite number in [%.1f, %.1f]",
                MapMarkersValidate.DRAW_DIST_MIN,
                MapMarkersValidate.DRAW_DIST_MAX
            )
        end
    end

    return {
        type = mType,
        size = sizeOut,
        colour = colOut,
        draw_distance = drawDist,
    }, nil
end

--- Validates and normalizes a full marker definition.
--- `opts.requireId` (bool): when true, `def.id` must be provided.
function MapMarkersValidate.validateEntry(def, opts)
    opts = opts or {}
    if type(def) ~= "table" then
        return nil, "marker definition must be a table"
    end

    local id = nil
    if def.id ~= nil or opts.requireId then
        local idVal, idErr = MapMarkersValidate.validateId(def.id)
        if idErr then
            return nil, idErr
        end
        id = idVal
    end

    local label, labelErr = MapMarkersValidate.validateLabel(def.label)
    if labelErr then
        return nil, labelErr
    end

    local coords, coordsErr = MapMarkersValidate.validateCoords(def.coords)
    if coordsErr then
        return nil, coordsErr
    end

    local sprite, spriteErr = MapMarkersValidate.validateSprite(def.sprite)
    if spriteErr then
        return nil, spriteErr
    end

    local rawColour = def.colour
    if rawColour == nil then
        rawColour = def.color
    end
    local colour, colourErr = MapMarkersValidate.validateColour(rawColour)
    if colourErr then
        return nil, colourErr
    end

    local scale, scaleErr = MapMarkersValidate.validateScale(def.scale)
    if scaleErr then
        return nil, scaleErr
    end

    local shortRange, srErr = MapMarkersValidate.validateShortRange(def.short_range)
    if srErr then
        return nil, srErr
    end

    local radius, radErr = MapMarkersValidate.validateRadius(def.radius)
    if radErr then
        return nil, radErr
    end

    local job, jobErr = MapMarkersValidate.validateJob(def.job)
    if jobErr then
        return nil, jobErr
    end

    local marker3d, mErr = MapMarkersValidate.validateMarker3D(def.marker)
    if mErr then
        return nil, mErr
    end

    return {
        id = id,
        label = label,
        coords = coords,
        sprite = sprite,
        colour = colour,
        scale = scale,
        short_range = shortRange,
        radius = radius,
        job = job,
        marker = marker3d,
    }, nil
end

--- Returns an independent copy of a normalized marker definition.
function MapMarkersValidate.copyMarker(m)
    if type(m) ~= "table" then
        return nil
    end
    local out = {
        id = m.id,
        label = m.label,
        coords = { x = m.coords.x, y = m.coords.y, z = m.coords.z },
        sprite = m.sprite,
        colour = m.colour,
        scale = m.scale,
        short_range = m.short_range == true,
        radius = m.radius,
        job = m.job,
        source = m.source,
    }
    if type(m.marker) == "table" then
        out.marker = {
            type = m.marker.type,
            size = { x = m.marker.size.x, y = m.marker.size.y, z = m.marker.size.z },
            colour = {
                r = m.marker.colour.r,
                g = m.marker.colour.g,
                b = m.marker.colour.b,
                a = m.marker.colour.a,
            },
            draw_distance = m.marker.draw_distance,
        }
    end
    return out
end
