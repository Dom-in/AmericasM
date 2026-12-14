-- Authoritative map marker store, MySQL persistence, exports, and ACE-gated `/marker` admin command.

local LOG_PREFIX = "[americasm-map-markers] "
local TABLE_NAME = "americasm_map_markers"

local CREATE_TABLE_SQL = [[
CREATE TABLE IF NOT EXISTS americasm_map_markers (
    id VARCHAR(64) NOT NULL,
    label VARCHAR(64) NOT NULL,
    x DOUBLE NOT NULL,
    y DOUBLE NOT NULL,
    z DOUBLE NOT NULL,
    sprite INT NOT NULL DEFAULT 1,
    colour INT NOT NULL DEFAULT 0,
    scale DOUBLE NOT NULL DEFAULT 0.9,
    short_range TINYINT NOT NULL DEFAULT 1,
    radius DOUBLE NULL,
    job VARCHAR(64) NULL,
    marker_type INT NULL,
    marker_size_x DOUBLE NULL,
    marker_size_y DOUBLE NULL,
    marker_size_z DOUBLE NULL,
    marker_r INT NULL,
    marker_g INT NULL,
    marker_b INT NULL,
    marker_a INT NULL,
    marker_draw_distance DOUBLE NULL,
    PRIMARY KEY (id)
)
]]

local UPSERT_SQL = [[
INSERT INTO americasm_map_markers (
    id, label, x, y, z, sprite, colour, scale, short_range, radius, job,
    marker_type, marker_size_x, marker_size_y, marker_size_z,
    marker_r, marker_g, marker_b, marker_a, marker_draw_distance
) VALUES (
    @id, @label, @x, @y, @z, @sprite, @colour, @scale, @short_range, @radius, @job,
    @marker_type, @marker_size_x, @marker_size_y, @marker_size_z,
    @marker_r, @marker_g, @marker_b, @marker_a, @marker_draw_distance
) ON DUPLICATE KEY UPDATE
    label = VALUES(label),
    x = VALUES(x),
    y = VALUES(y),
    z = VALUES(z),
    sprite = VALUES(sprite),
    colour = VALUES(colour),
    scale = VALUES(scale),
    short_range = VALUES(short_range),
    radius = VALUES(radius),
    job = VALUES(job),
    marker_type = VALUES(marker_type),
    marker_size_x = VALUES(marker_size_x),
    marker_size_y = VALUES(marker_size_y),
    marker_size_z = VALUES(marker_size_z),
    marker_r = VALUES(marker_r),
    marker_g = VALUES(marker_g),
    marker_b = VALUES(marker_b),
    marker_a = VALUES(marker_a),
    marker_draw_distance = VALUES(marker_draw_distance)
]]

local DELETE_SQL = "DELETE FROM americasm_map_markers WHERE id = @id"
local SELECT_ALL_SQL = "SELECT * FROM americasm_map_markers ORDER BY id"

local markersById = {}
local markerOrder = {}
local nextRuntimeSeq = 1
local syncSeq = 0
local dbAvailable = false
local pendingDbWrites = 0
local lastError = nil

local function logInfo(msg)
    print(LOG_PREFIX .. tostring(msg))
end

local function logWarn(msg)
    print(LOG_PREFIX .. "[WARN] " .. tostring(msg))
end

-- Same ACE permission pattern as `americasm-admin`.
local function parsePlayerId(raw)
    local n = tonumber(raw)
    if type(n) ~= "number" or n ~= n or n < 1 or n > 65535 or math.floor(n) ~= n then
        return nil
    end
    return math.floor(n)
end

local function replyAdmin(src, msg)
    local text = tostring(msg)
    if src and src > 0 then
        TriggerClientEvent("cta:ui:chatMessage", src, "Markers", text)
    else
        logInfo(text)
    end
end

local function requireAdminPermission(src, cmdName)
    if src == 0 then
        return true
    end
    local pid = parsePlayerId(src)
    if pid == nil then
        return false
    end
    local perm = "command." .. cmdName
    if lib.isAllowed(pid, perm) then
        return true
    end
    replyAdmin(pid, "[DENIED] Missing permission: " .. perm)
    return false
end

local function runDbWrite(sql, params)
    if not dbAvailable or type(MySQL) ~= "table" then
        return true
    end
    local function enqueueWrite()
        pendingDbWrites = pendingDbWrites + 1
        MySQL.query(sql, params, function()
            pendingDbWrites = math.max(0, pendingDbWrites - 1)
        end)
    end
    if pendingDbWrites > 0 then
        enqueueWrite()
        return true
    end
    local ok, err = pcall(MySQL.query.await, sql, params)
    if ok then
        return true
    end
    local msg = tostring(err)
    if string.find(msg, "maximum DB calls per tick", 1, true) then
        enqueueWrite()
        return true
    end
    logWarn("database write failed: " .. msg)
    return false, msg
end

local function markerToDbParams(m)
    local params = {
        ["@id"] = m.id,
        ["@label"] = m.label,
        ["@x"] = m.coords.x,
        ["@y"] = m.coords.y,
        ["@z"] = m.coords.z,
        ["@sprite"] = m.sprite,
        ["@colour"] = m.colour,
        ["@scale"] = m.scale,
        ["@short_range"] = m.short_range and 1 or 0,
        ["@radius"] = m.radius,
        ["@job"] = m.job,
    }
    if type(m.marker) == "table" then
        params["@marker_type"] = m.marker.type
        params["@marker_size_x"] = m.marker.size.x
        params["@marker_size_y"] = m.marker.size.y
        params["@marker_size_z"] = m.marker.size.z
        params["@marker_r"] = m.marker.colour.r
        params["@marker_g"] = m.marker.colour.g
        params["@marker_b"] = m.marker.colour.b
        params["@marker_a"] = m.marker.colour.a
        params["@marker_draw_distance"] = m.marker.draw_distance
    end
    return params
end

local function rowToMarkerDef(row)
    local def = {
        id = row.id,
        label = row.label,
        coords = {
            x = tonumber(row.x),
            y = tonumber(row.y),
            z = tonumber(row.z),
        },
        sprite = tonumber(row.sprite),
        colour = tonumber(row.colour),
        scale = tonumber(row.scale),
        short_range = (tonumber(row.short_range) or 1) ~= 0,
        radius = row.radius ~= nil and tonumber(row.radius) or nil,
        job = row.job,
    }
    if row.marker_type ~= nil then
        def.marker = {
            type = tonumber(row.marker_type),
            size = {
                x = tonumber(row.marker_size_x) or 1.5,
                y = tonumber(row.marker_size_y) or 1.5,
                z = tonumber(row.marker_size_z) or 1.0,
            },
            colour = {
                r = tonumber(row.marker_r) or 255,
                g = tonumber(row.marker_g) or 200,
                b = tonumber(row.marker_b) or 0,
                a = tonumber(row.marker_a) or 180,
            },
            draw_distance = tonumber(row.marker_draw_distance) or MapMarkersValidate.DEFAULT_DRAW_DISTANCE,
        }
    end
    return def
end

local function insertOrdered(m)
    if markersById[m.id] == nil then
        markerOrder[#markerOrder + 1] = m.id
    end
    markersById[m.id] = m
end

local function removeOrdered(id)
    markersById[id] = nil
    for i = 1, #markerOrder do
        if markerOrder[i] == id then
            table.remove(markerOrder, i)
            break
        end
    end
end

local function generateRuntimeId(label)
    local slug = string.lower(tostring(label or "marker"))
    slug = string.gsub(slug, "[^%w]+", "_")
    slug = string.gsub(slug, "^_+", "")
    slug = string.gsub(slug, "_+$", "")
    if #slug == 0 then
        slug = "marker"
    elseif #slug > 32 then
        slug = string.sub(slug, 1, 32)
    end
    while true do
        local candidate = string.format("rt_%s_%d", slug, nextRuntimeSeq)
        nextRuntimeSeq = nextRuntimeSeq + 1
        if markersById[candidate] == nil then
            return candidate
        end
    end
end

local function getMarkersSnapshot()
    local out = {}
    for i = 1, #markerOrder do
        local m = markersById[markerOrder[i]]
        if m ~= nil then
            out[#out + 1] = MapMarkersValidate.copyMarker(m)
        end
    end
    return out
end

--- Validates a list of config entries, logging a clear warning for every rejected entry.
local function validateConfigList(entries)
    local valid = {}
    local errors = {}
    if type(entries) ~= "table" then
        local msg = "MapMarkersConfig.markers must be a table"
        logWarn(msg)
        errors[#errors + 1] = msg
        return { valid = valid, errors = errors }
    end
    local seen = {}
    for idx, raw in ipairs(entries) do
        local rawId = type(raw) == "table" and tostring(raw.id or "?") or "?"
        local norm, err = MapMarkersValidate.validateEntry(raw, { requireId = true })
        if norm == nil then
            local msg = string.format("skipping invalid config marker #%d (%s): %s", idx, rawId, tostring(err))
            logWarn(msg)
            errors[#errors + 1] = msg
        elseif seen[norm.id] then
            local msg = string.format("skipping duplicate config marker #%d (%s): duplicate id", idx, norm.id)
            logWarn(msg)
            errors[#errors + 1] = msg
        else
            seen[norm.id] = true
            norm.source = "config"
            valid[#valid + 1] = norm
        end
    end
    return { valid = valid, errors = errors }
end

local function ensureDbReady()
    if type(MySQL) ~= "table" or type(MySQL.query) ~= "table" or type(MySQL.query.await) ~= "function" then
        logWarn("americasm-mysql unavailable; runtime markers will not persist across restarts")
        dbAvailable = false
        return false
    end
    local ok, err = pcall(MySQL.query.await, CREATE_TABLE_SQL)
    if not ok then
        logWarn("failed to initialize table " .. TABLE_NAME .. ": " .. tostring(err))
        dbAvailable = false
        return false
    end
    dbAvailable = true
    return true
end

-- Sends the authoritative marker list one item per event so every reliable message stays
-- well within the LMP2 900-byte wire field limit regardless of how many markers are configured.
local function sendFullSync(target)
    syncSeq = syncSeq + 1
    local seq = syncSeq
    local list = getMarkersSnapshot()
    TriggerClientEvent("americasm:mapMarkers:syncBegin", target, seq, #list)
    for i = 1, #list do
        TriggerClientEvent("americasm:mapMarkers:syncItem", target, seq, list[i])
    end
    TriggerClientEvent("americasm:mapMarkers:syncEnd", target, seq, #list)
end

local function loadAllMarkers(resyncClients)
    markersById = {}
    markerOrder = {}

    local cfgEntries = (type(MapMarkersConfig) == "table" and MapMarkersConfig.markers) or {}
    local cfgResult = validateConfigList(cfgEntries)
    for i = 1, #cfgResult.valid do
        insertOrdered(cfgResult.valid[i])
    end

    local loadedRuntime = 0
    if ensureDbReady() then
        local ok, rows = pcall(MySQL.query.await, SELECT_ALL_SQL)
        if ok and type(rows) == "table" then
            for idx = 1, #rows do
                local rawDef = rowToMarkerDef(rows[idx])
                local norm, err = MapMarkersValidate.validateEntry(rawDef, { requireId = true })
                if norm == nil then
                    logWarn(string.format("skipping invalid database marker #%d (%s): %s", idx, tostring(rawDef.id), tostring(err)))
                elseif markersById[norm.id] ~= nil then
                    logWarn(string.format("database marker '%s' conflicts with config marker; keeping config entry", norm.id))
                else
                    norm.source = "runtime"
                    insertOrdered(norm)
                    loadedRuntime = loadedRuntime + 1
                end
            end
        elseif not ok then
            logWarn("failed to load runtime markers from database: " .. tostring(rows))
        end
    end

    logInfo(string.format("loaded %d config marker(s) and %d persisted runtime marker(s)", #cfgResult.valid, loadedRuntime))
    if resyncClients then
        sendFullSync(-1)
    end
    return #markerOrder
end

-- ============================================================================
-- Server Exports
-- ============================================================================

local function addMarker(def)
    lastError = nil
    local norm, err = MapMarkersValidate.validateEntry(def, { requireId = false })
    if norm == nil then
        lastError = err
        logWarn("addMarker rejected: " .. tostring(err))
        return nil, err
    end
    if norm.id == nil then
        norm.id = generateRuntimeId(norm.label)
    elseif markersById[norm.id] ~= nil then
        local dupErr = "duplicate marker id: " .. norm.id
        lastError = dupErr
        logWarn("addMarker rejected: " .. dupErr)
        return nil, dupErr
    end
    norm.source = "runtime"
    local ok, dbErr = runDbWrite(UPSERT_SQL, markerToDbParams(norm))
    if not ok then
        local pErr = "persistence failed: " .. tostring(dbErr)
        lastError = pErr
        return nil, pErr
    end
    insertOrdered(norm)
    TriggerClientEvent("americasm:mapMarkers:add", -1, MapMarkersValidate.copyMarker(norm))
    return norm.id, nil
end

local function removeMarker(id)
    lastError = nil
    local cleanId, idErr = MapMarkersValidate.validateId(id)
    if cleanId == nil then
        lastError = idErr
        return false, idErr
    end
    local existing = markersById[cleanId]
    if existing == nil then
        local notFoundErr = "marker not found: " .. cleanId
        lastError = notFoundErr
        return false, notFoundErr
    end
    if existing.source == "runtime" then
        local ok, dbErr = runDbWrite(DELETE_SQL, { ["@id"] = cleanId })
        if not ok then
            local pErr = "persistence failed: " .. tostring(dbErr)
            lastError = pErr
            return false, pErr
        end
    end
    removeOrdered(cleanId)
    TriggerClientEvent("americasm:mapMarkers:remove", -1, cleanId)
    return true, nil
end

local function updateMarker(id, partial)
    lastError = nil
    local cleanId, idErr = MapMarkersValidate.validateId(id)
    if cleanId == nil then
        lastError = idErr
        return false, idErr
    end
    local existing = markersById[cleanId]
    if existing == nil then
        local notFoundErr = "marker not found: " .. cleanId
        lastError = notFoundErr
        return false, notFoundErr
    end
    if type(partial) ~= "table" then
        lastError = "partial update must be a table"
        return false, lastError
    end
    if partial.id ~= nil and partial.id ~= cleanId then
        lastError = "cannot change marker id"
        return false, lastError
    end

    local merged = MapMarkersValidate.copyMarker(existing)
    if partial.label ~= nil then
        merged.label = partial.label
    end
    if partial.coords ~= nil then
        if type(partial.coords) ~= "table" then
            lastError = "coords must be a table { x, y, z }"
            return false, lastError
        end
        merged.coords = {
            x = partial.coords.x ~= nil and partial.coords.x or merged.coords.x,
            y = partial.coords.y ~= nil and partial.coords.y or merged.coords.y,
            z = partial.coords.z ~= nil and partial.coords.z or merged.coords.z,
        }
    end
    if partial.sprite ~= nil then
        merged.sprite = partial.sprite
    end
    if partial.colour ~= nil then
        merged.colour = partial.colour
    elseif partial.color ~= nil then
        merged.colour = partial.color
    end
    if partial.scale ~= nil then
        merged.scale = partial.scale
    end
    if partial.short_range ~= nil then
        merged.short_range = partial.short_range
    end
    if partial.radius == false then
        merged.radius = nil
    elseif partial.radius ~= nil then
        merged.radius = partial.radius
    end
    if partial.job == false then
        merged.job = nil
    elseif partial.job ~= nil then
        merged.job = partial.job
    end
    if partial.marker == false then
        merged.marker = nil
    elseif partial.marker ~= nil then
        merged.marker = partial.marker
    end

    local norm, err = MapMarkersValidate.validateEntry(merged, { requireId = true })
    if norm == nil then
        lastError = err
        return false, err
    end
    norm.source = existing.source

    if norm.source == "runtime" then
        local ok, dbErr = runDbWrite(UPSERT_SQL, markerToDbParams(norm))
        if not ok then
            local pErr = "persistence failed: " .. tostring(dbErr)
            lastError = pErr
            return false, pErr
        end
    end

    markersById[cleanId] = norm
    TriggerClientEvent("americasm:mapMarkers:update", -1, MapMarkersValidate.copyMarker(norm))
    return true, nil
end

local function getMarkers()
    return getMarkersSnapshot()
end

local function getLastError()
    return lastError
end

exports("addMarker", addMarker)
exports("removeMarker", removeMarker)
exports("updateMarker", updateMarker)
exports("getMarkers", getMarkers)
exports("getLastError", getLastError)
exports("validateConfigList", validateConfigList)
exports("reloadFromStorage", function()
    return loadAllMarkers(true)
end)

-- ============================================================================
-- Admin Command: /marker add <label> [sprite] [colour] | remove <id> | list
-- ============================================================================

local function stripQuotes(s)
    if type(s) ~= "string" then
        return ""
    end
    if #s >= 2 then
        local first = string.sub(s, 1, 1)
        local last = string.sub(s, -1)
        if (first == '"' and last == '"') or (first == "'" and last == "'") then
            return string.sub(s, 2, -2)
        end
    end
    return s
end

local function parseAddArgs(args)
    if type(args) ~= "table" or #args < 2 then
        return nil, nil, nil, "Usage: /marker add <label> [sprite] [colour]"
    end
    local n = #args
    local labelEnd = n
    local sprite = 1
    local colour = 0

    if n >= 4 and tonumber(args[n]) ~= nil and tonumber(args[n - 1]) ~= nil then
        colour = tonumber(args[n])
        sprite = tonumber(args[n - 1])
        labelEnd = n - 2
    elseif n >= 3 and tonumber(args[n]) ~= nil then
        sprite = tonumber(args[n])
        labelEnd = n - 1
    end

    local parts = {}
    for i = 2, labelEnd do
        parts[#parts + 1] = tostring(args[i])
    end
    local label = stripQuotes(table.concat(parts, " "))
    return label, sprite, colour, nil
end

local function handleMarkerCommand(src, args)
    if not requireAdminPermission(src, "marker") then
        return false, "ace_denied"
    end
    local sub = type(args) == "table" and args[1] and string.lower(tostring(args[1])) or ""
    if sub == "add" then
        local label, sprite, colour, parseErr = parseAddArgs(args)
        if parseErr then
            replyAdmin(src, parseErr)
            return false, parseErr
        end
        if src == 0 then
            local msg = "Console has no in-world position; run /marker add in-game or call exports['americasm-map-markers']:addMarker(...)"
            replyAdmin(src, msg)
            return false, msg
        end
        local x, y, z = GetPlayerCoords(src)
        if x == nil or y == nil or z == nil then
            local msg = "Your coordinates are not available yet."
            replyAdmin(src, msg)
            return false, msg
        end
        local id, err = addMarker({
            label = label,
            coords = { x = x, y = y, z = z },
            sprite = sprite,
            colour = colour,
        })
        if id == nil then
            replyAdmin(src, "Could not add marker: " .. tostring(err))
            return false, err
        end
        replyAdmin(src, string.format("Added marker '%s' (id=%s, sprite=%d, colour=%d) at (%.1f, %.1f, %.1f).", label, id, sprite, colour, x, y, z))
        return true, id
    elseif sub == "remove" then
        local id = type(args) == "table" and args[2] or nil
        if id == nil or tostring(id) == "" then
            local msg = "Usage: /marker remove <id>"
            replyAdmin(src, msg)
            return false, msg
        end
        local ok, err = removeMarker(tostring(id))
        if not ok then
            replyAdmin(src, "Could not remove marker: " .. tostring(err))
            return false, err
        end
        replyAdmin(src, "Removed marker: " .. tostring(id))
        return true, tostring(id)
    elseif sub == "list" then
        local list = getMarkersSnapshot()
        if #list == 0 then
            replyAdmin(src, "No map markers configured.")
            return true, "0"
        end
        replyAdmin(src, string.format("Map markers (%d):", #list))
        for i = 1, #list do
            local m = list[i]
            local jobSuffix = m.job and (" job=" .. m.job) or ""
            replyAdmin(src, string.format(
                "  %s | %s | (%.1f, %.1f, %.1f) sprite=%d colour=%d [%s]%s",
                m.id, m.label, m.coords.x, m.coords.y, m.coords.z, m.sprite, m.colour, tostring(m.source), jobSuffix
            ))
        end
        return true, tostring(#list)
    else
        local msg = "Usage: /marker add <label> [sprite] [colour] | /marker remove <id> | /marker list"
        replyAdmin(src, msg)
        return false, msg
    end
end

RegisterCommand("marker", function(src, args)
    handleMarkerCommand(src, args)
end, true)

-- Safe export for player-scoped automated testing; refuses src == 0 so callers cannot bypass ACE.
exports("runMarkerCommand", function(src, args)
    local pid = parsePlayerId(src)
    if pid == nil then
        return { ok = false, reason = "invalid player id" }
    end
    local ok, detail = handleMarkerCommand(pid, args)
    if ok then
        return { ok = true, value = detail }
    end
    return { ok = false, reason = detail }
end)

-- ============================================================================
-- Client Sync Lifecycle
-- ============================================================================

AddEventHandler("playerJoining", function(playerId)
    local pid = parsePlayerId(playerId) or parsePlayerId(source)
    if pid == nil then
        return
    end
    sendFullSync(pid)
end)

RegisterNetEvent("americasm:mapMarkers:requestSync")
AddEventHandler("americasm:mapMarkers:requestSync", function()
    local pid = parsePlayerId(source)
    if pid == nil then
        return
    end
    if not lib.throttle("mapMarkers:sync", pid, 4, 1) then
        return
    end
    sendFullSync(pid)
end)

-- Initialize authoritative marker list (config + persisted DB rows) on resource start.
loadAllMarkers(false)
