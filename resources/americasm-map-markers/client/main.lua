-- Client map marker renderer: full sync + deltas, Lua blip natives, optional ASX job filter,
-- proximity 3D ground markers via `lib.points`, and clean `onResourceStop` teardown.

local LOG_PREFIX = "[americasm-map-markers] "

local definitions = {}
local rendered = {}
local hasSynced = false
local activeSyncSeq = nil
local blipCapWarned = false

local asxRunning = false
local currentJob = nil

-- Ring/cylinder ground marker types (matches AmericasM world marker kind mapping).
local RING_MARKER_TYPES = {
    [0] = true,
    [1] = true,
    [23] = true,
    [25] = true,
    [26] = true,
    [27] = true,
    [28] = true,
}

local function extractJobName(job)
    if type(job) == "table" and type(job.name) == "string" and #job.name > 0 then
        return string.lower(job.name)
    end
    if type(job) == "string" and #job > 0 then
        return string.lower(job)
    end
    return nil
end

-- Probes `asx-core` via its client export. If `asx-core` is not running, the job filter is ignored.
local function probeAsxJob()
    if type(exports) ~= "table" and type(exports) ~= "userdata" then
        return
    end
    local ok, data = pcall(function()
        local core = exports["asx-core"]
        if core == nil then
            error("asx-core unavailable")
        end
        return core:GetPlayerData()
    end)
    if ok then
        asxRunning = true
        currentJob = type(data) == "table" and extractJobName(data.job) or nil
    end
end

local function isVisibleForCurrentJob(def)
    if type(def) ~= "table" then
        return false
    end
    if def.job == nil or def.job == "" then
        return true
    end
    if not asxRunning then
        return true
    end
    return currentJob ~= nil and currentJob == string.lower(def.job)
end

local function resolveWorldMarkerKind(mType, sz)
    local t = math.floor(tonumber(mType) or 1)
    if RING_MARKER_TYPES[t] then
        return (sz >= 3.0) and 2 or 0
    end
    return 1
end

local function createBlipForMarker(def)
    if type(AddBlipForCoord) ~= "function" then
        return nil, nil
    end
    local c = def.coords
    local blip = AddBlipForCoord(c.x, c.y, c.z)
    if type(blip) ~= "number" or blip <= 0 then
        if not blipCapWarned then
            blipCapWarned = true
            print(LOG_PREFIX .. "[WARN] AddBlipForCoord returned 0 (resource blip cap reached)")
        end
        return nil, nil
    end

    if type(SetBlipSprite) == "function" then
        SetBlipSprite(blip, def.sprite)
    end
    if type(SetBlipColour) == "function" then
        SetBlipColour(blip, def.colour)
    end
    if type(SetBlipScale) == "function" then
        SetBlipScale(blip, def.scale)
    end
    if type(SetBlipAsShortRange) == "function" then
        SetBlipAsShortRange(blip, def.short_range == true)
    end
    if type(BeginTextCommandSetBlipName) == "function"
        and type(AddTextComponentString) == "function"
        and type(EndTextCommandSetBlipName) == "function"
    then
        BeginTextCommandSetBlipName("STRING")
        AddTextComponentString(def.label)
        EndTextCommandSetBlipName(blip)
    end

    local radiusBlip = nil
    if type(def.radius) == "number" and def.radius > 0 and type(AddBlipForRadius) == "function" then
        local rb = AddBlipForRadius(c.x, c.y, c.z, def.radius)
        if type(rb) == "number" and rb > 0 then
            if type(SetBlipColour) == "function" then
                SetBlipColour(rb, def.colour)
            end
            if type(SetBlipAlpha) == "function" then
                SetBlipAlpha(rb, 128)
            end
            radiusBlip = rb
        end
    end

    return blip, radiusBlip
end

local function removeWorldMarkerIfPresent(entry)
    if entry.worldMarker ~= nil then
        if type(RemoveWorldMarker) == "function" then
            RemoveWorldMarker(entry.worldMarker)
        end
        entry.worldMarker = nil
    end
end

local function createPointForMarker(def, entry)
    local m = def.marker
    if type(m) ~= "table" or type(lib) ~= "table" or type(lib.points) ~= "table" then
        return nil
    end
    local c = def.coords
    local sz = m.size
    local col = m.colour
    local drawDist = m.draw_distance or 25.0
    local mType = m.type or 1

    return lib.points.new({
        coords = { x = c.x, y = c.y, z = c.z },
        distance = drawDist,
        markerId = def.id,
        onEnter = function()
            entry.inRange = true
            if type(DrawMarker) ~= "function" and type(RegisterWorldMarker) == "function" and entry.worldMarker == nil then
                local h = RegisterWorldMarker({
                    x = c.x,
                    y = c.y,
                    z = c.z,
                    kind = resolveWorldMarkerKind(mType, sz.z),
                    drawDist = drawDist,
                    scale = { x = sz.x, y = sz.y, z = sz.z },
                    color = { r = col.r, g = col.g, b = col.b, a = col.a },
                })
                if type(h) == "number" and h > 0 then
                    entry.worldMarker = h
                end
            end
        end,
        nearby = function()
            if type(DrawMarker) == "function" then
                DrawMarker(
                    mType,
                    c.x, c.y, c.z,
                    0.0, 0.0, 0.0,
                    0.0, 0.0, 0.0,
                    sz.x, sz.y, sz.z,
                    col.r, col.g, col.b, col.a,
                    false, false, 2, false, nil, nil, false
                )
                entry.drawCount = (entry.drawCount or 0) + 1
            end
        end,
        onExit = function()
            entry.inRange = false
            removeWorldMarkerIfPresent(entry)
        end,
    })
end

local function teardownRendered(id)
    local entry = rendered[id]
    if entry == nil then
        return
    end
    rendered[id] = nil
    if entry.point ~= nil then
        entry.point:remove()
        entry.point = nil
    end
    removeWorldMarkerIfPresent(entry)
    if entry.radiusBlip ~= nil and type(RemoveBlip) == "function" then
        RemoveBlip(entry.radiusBlip)
        entry.radiusBlip = nil
    end
    if entry.blip ~= nil and type(RemoveBlip) == "function" then
        RemoveBlip(entry.blip)
        entry.blip = nil
    end
end

local function clearAllRendered()
    local ids = {}
    for id in pairs(rendered) do
        ids[#ids + 1] = id
    end
    for i = 1, #ids do
        teardownRendered(ids[i])
    end
    blipCapWarned = false
end

local function mountMarker(def)
    if type(def) ~= "table" or type(def.id) ~= "string" then
        return
    end
    teardownRendered(def.id)
    if not isVisibleForCurrentJob(def) then
        return
    end
    local blip, radiusBlip = createBlipForMarker(def)
    local entry = {
        id = def.id,
        def = def,
        blip = blip,
        radiusBlip = radiusBlip,
        point = nil,
        worldMarker = nil,
        inRange = false,
        drawCount = 0,
    }
    entry.point = createPointForMarker(def, entry)
    rendered[def.id] = entry
end

local function reconcileVisibility()
    for id, def in pairs(definitions) do
        local shouldShow = isVisibleForCurrentJob(def)
        local isShown = rendered[id] ~= nil
        if shouldShow and not isShown then
            mountMarker(def)
        elseif not shouldShow and isShown then
            teardownRendered(id)
        end
    end
end

-- ============================================================================
-- Server Sync & Delta Handlers
-- ============================================================================

RegisterNetEvent("americasm:mapMarkers:syncBegin")
AddEventHandler("americasm:mapMarkers:syncBegin", function(seq)
    hasSynced = true
    activeSyncSeq = seq
    probeAsxJob()
    clearAllRendered()
    definitions = {}
end)

RegisterNetEvent("americasm:mapMarkers:syncItem")
AddEventHandler("americasm:mapMarkers:syncItem", function(seq, def)
    if activeSyncSeq ~= nil and seq ~= activeSyncSeq then
        return
    end
    if type(def) ~= "table" or type(def.id) ~= "string" then
        return
    end
    definitions[def.id] = def
    mountMarker(def)
end)

RegisterNetEvent("americasm:mapMarkers:syncEnd")
AddEventHandler("americasm:mapMarkers:syncEnd", function(seq)
    if activeSyncSeq ~= nil and seq ~= activeSyncSeq then
        return
    end
    hasSynced = true
end)

RegisterNetEvent("americasm:mapMarkers:sync")
AddEventHandler("americasm:mapMarkers:sync", function(list)
    hasSynced = true
    activeSyncSeq = nil
    probeAsxJob()
    clearAllRendered()
    definitions = {}
    if type(list) ~= "table" then
        return
    end
    for i = 1, #list do
        local def = list[i]
        if type(def) == "table" and type(def.id) == "string" then
            definitions[def.id] = def
            mountMarker(def)
        end
    end
end)

RegisterNetEvent("americasm:mapMarkers:add")
AddEventHandler("americasm:mapMarkers:add", function(def)
    if type(def) ~= "table" or type(def.id) ~= "string" then
        return
    end
    definitions[def.id] = def
    mountMarker(def)
end)

RegisterNetEvent("americasm:mapMarkers:update")
AddEventHandler("americasm:mapMarkers:update", function(def)
    if type(def) ~= "table" or type(def.id) ~= "string" then
        return
    end
    definitions[def.id] = def
    mountMarker(def)
end)

RegisterNetEvent("americasm:mapMarkers:remove")
AddEventHandler("americasm:mapMarkers:remove", function(id)
    if type(id) ~= "string" then
        return
    end
    definitions[id] = nil
    teardownRendered(id)
end)

-- Optional ASX job lifecycle events (no-op unless ASX is active).
RegisterNetEvent("asx:playerLoaded")
AddEventHandler("asx:playerLoaded", function(data)
    asxRunning = true
    currentJob = type(data) == "table" and extractJobName(data.job) or nil
    reconcileVisibility()
end)

RegisterNetEvent("asx:setJob")
AddEventHandler("asx:setJob", function(job)
    asxRunning = true
    currentJob = extractJobName(job)
    reconcileVisibility()
end)

RegisterNetEvent("asx:playerLogout")
AddEventHandler("asx:playerLogout", function()
    asxRunning = true
    currentJob = nil
    reconcileVisibility()
end)

AddEventHandler("onResourceStop", function(resName)
    if resName ~= GetCurrentResourceName() then
        return
    end
    clearAllRendered()
    definitions = {}
end)

-- ============================================================================
-- Read-Only Inspection Exports
-- ============================================================================

exports("getActiveMarkerCount", function()
    local n = 0
    for _ in pairs(rendered) do
        n = n + 1
    end
    return n
end)

exports("getActiveMarkerIds", function()
    local ids = {}
    for id in pairs(rendered) do
        ids[#ids + 1] = id
    end
    table.sort(ids)
    return ids
end)

exports("getRenderedMarker", function(id)
    local entry = rendered[id]
    if entry == nil then
        return nil
    end
    local def = entry.def
    local blipAlive = entry.blip ~= nil and (type(DoesBlipExist) ~= "function" or DoesBlipExist(entry.blip) == true)
    local radiusAlive = entry.radiusBlip ~= nil and (type(DoesBlipExist) ~= "function" or DoesBlipExist(entry.radiusBlip) == true)
    return {
        id = entry.id,
        label = def.label,
        coords = { x = def.coords.x, y = def.coords.y, z = def.coords.z },
        sprite = def.sprite,
        colour = def.colour,
        scale = def.scale,
        short_range = def.short_range == true,
        radius = def.radius,
        job = def.job,
        blip = entry.blip,
        blipExists = blipAlive,
        radiusBlip = entry.radiusBlip,
        radiusBlipExists = radiusAlive,
        hasPoint = entry.point ~= nil,
        worldMarker = entry.worldMarker,
        inRange = entry.inRange == true,
        drawCount = entry.drawCount or 0,
    }
end)

exports("getActiveBlipHandles", function()
    local out = {}
    for _, entry in pairs(rendered) do
        if entry.blip ~= nil then
            out[#out + 1] = entry.blip
        end
        if entry.radiusBlip ~= nil then
            out[#out + 1] = entry.radiusBlip
        end
    end
    table.sort(out)
    return out
end)

-- Initial probe + request sync when resource starts or restarts mid-session.
probeAsxJob()
CreateThread(function()
    if not hasSynced then
        TriggerServerEvent("americasm:mapMarkers:requestSync")
    end
end)
