-- Server-authoritative staff command & menu controller (/noclip, /spectate, /tpwp, /heal, /dv, /car).
-- Strictly gated via `americasm-permissions` (`admin.*`), fail-closed, with zero client self-elevation.

local noclipActive = {}    -- [playerId] = true
local spectateTarget = {}  -- [playerId] = targetPlayerId
local spectateOrigin = {}  -- [playerId] = { x, y, z } where staff stood before spectating
local auditLog = {}        -- ring buffer of recent staff actions

local function parsePlayerId(raw)
    local n = tonumber(raw)
    if not AdminIsFiniteNumber(n) or math.floor(n) ~= n then
        return nil
    end
    local pid = math.floor(n)
    if pid < 1 or pid > 65535 then
        return nil
    end
    return pid
end

local function parseCoordZ(raw)
    local n = tonumber(raw)
    if not AdminIsFiniteNumber(n) or n < -500.0 or n > 5000.0 then
        return nil
    end
    return n
end

local function parseCoord(raw)
    local n = tonumber(raw)
    if not AdminIsFiniteNumber(n) then
        return nil
    end
    if math.abs(n) > AdminMenuConfig.maxTeleportCoord then
        return nil
    end
    return n
end

local GROUP_RANK = {
    user = 10,
    vip = 20,
    police = 30,
    ems = 30,
    mod = 50,
    admin = 80,
    owner = 100,
}

local function groupRankOf(pid)
    local ok, group = pcall(function()
        return exports["americasm-permissions"]:GetGroup(pid)
    end)
    if not ok then
        return nil
    end
    return GROUP_RANK[group]
end

local function canActOnTarget(src, tid)
    if src == 0 or src == tid or exports["americasm-permissions"] == nil then
        return true
    end
    local actor = parsePlayerId(src)
    local actorRank = actor ~= nil and groupRankOf(actor) or nil
    local targetRank = groupRankOf(tid)
    if actorRank == nil or targetRank == nil or actorRank > targetRank then
        return true
    end
    return false
end

local function requireAdminPermission(src, perm)
    -- Server console (src == 0) is trusted; all network clients MUST pass americasm-permissions or native ACE (fail-closed).
    if src == 0 then
        return true
    end
    local pid = parsePlayerId(src)
    if pid == nil or type(perm) ~= "string" or perm == "" then
        return false
    end
    if lib.isAllowed(pid, perm) then
        return true
    end
    return false
end

local function appendAudit(actorSrc, action, detail)
    auditLog[#auditLog + 1] = {
        at = os.time(),
        actor = actorSrc,
        action = tostring(action),
        detail = AdminEscapeJson(detail),
    }
    if #auditLog > AdminMenuConfig.maxAuditEntries then
        table.remove(auditLog, 1)
    end
end

local function notifyStaff(src, msg)
    local pid = parsePlayerId(src)
    if pid ~= nil then
        TriggerClientEvent("cta:ui:chatMessage", pid, "AdminMenu", tostring(msg))
    end
end

-- The client camera follows the target; the staff ped travels with it (hidden from others)
-- so the server keeps streaming the target's area. Back to the start spot afterwards.
local function endSpectate(staffPid, restore)
    spectateTarget[staffPid] = nil
    SetStateBag("player:" .. tostring(staffPid), "admin:spectate", 0, true)
    TriggerClientEvent("cta:adminmenu:setSpectate", staffPid, 0)
    local origin = spectateOrigin[staffPid]
    spectateOrigin[staffPid] = nil
    if restore and origin ~= nil and type(SetPlayerCoords) == "function" then
        pcall(SetPlayerCoords, staffPid, origin.x, origin.y, origin.z)
    end
end

local DV_NEARBY_RADIUS_M = 8.0

-- The car the staff member sits in, else the closest known car within a few metres.
local function vehicleToDelete(pid)
    if type(GetPlayerVehicle) == "function" then
        local ok, netId = pcall(GetPlayerVehicle, pid)
        if ok and AdminIsFiniteNumber(netId) and netId > 0 then
            return netId
        end
    end
    if type(GetKnownVehicles) ~= "function" or type(GetVehicleState) ~= "function" then
        return nil
    end
    local px, py, pz = GetPlayerCoords(pid)
    if not AdminIsFiniteNumber(px) or not AdminIsFiniteNumber(py) or not AdminIsFiniteNumber(pz) then
        return nil
    end
    local okList, ids = pcall(GetKnownVehicles)
    if not okList or type(ids) ~= "table" then
        return nil
    end
    local best, bestD2 = nil, DV_NEARBY_RADIUS_M * DV_NEARBY_RADIUS_M
    for _, netId in ipairs(ids) do
        local okState, st = pcall(GetVehicleState, netId)
        if okState and type(st) == "table" and AdminIsFiniteNumber(st.x) and AdminIsFiniteNumber(st.y) and AdminIsFiniteNumber(st.z) then
            local dx, dy, dz = st.x - px, st.y - py, st.z - pz
            local d2 = dx * dx + dy * dy + dz * dz
            if d2 <= bestD2 then
                best, bestD2 = netId, d2
            end
        end
    end
    return best
end

local function executeAdminAction(src, action, args)
    if not AdminMenuConfig.enabled then
        return false, "admin menu is disabled"
    end
    local perm = AdminMenuConfig.actionPermissions[action]
    if perm == nil then
        return false, "unknown admin action"
    end
    if not requireAdminPermission(src, perm) then
        appendAudit(src, "denied:" .. action, "missing " .. perm)
        return false, "missing permission: " .. perm
    end

    local actorPid = parsePlayerId(src)
    args = (type(args) == "table") and args or {}

    if action == "noclip" then
        if actorPid == nil then
            return false, "noclip requires an in-game player"
        end
        local nextState = not (noclipActive[actorPid] == true)
        if nextState and type(IsPlayerInVehicle) == "function" and IsPlayerInVehicle(actorPid) then
            return false, "leave the vehicle first"
        end
        noclipActive[actorPid] = nextState or nil
        SetStateBag("player:" .. tostring(actorPid), "admin:noclip", nextState, true)
        TriggerClientEvent("cta:adminmenu:setNoclip", actorPid, nextState)
        appendAudit(actorPid, "noclip", nextState and "on" or "off")
        return true, "Noclip " .. (nextState and "ENABLED" or "DISABLED") .. "."
    end

    if action == "spectate" then
        if actorPid == nil then
            return false, "spectate requires an in-game player"
        end
        local arg1 = args[1]
        if arg1 == nil or string.lower(tostring(arg1)) == "off" then
            endSpectate(actorPid, true)
            appendAudit(actorPid, "spectate", "off")
            return true, "Stopped spectating."
        end
        local targetPid = parsePlayerId(arg1)
        if targetPid == nil or targetPid == actorPid then
            return false, "invalid spectate target player id"
        end
        if not canActOnTarget(actorPid, targetPid) then
            appendAudit(actorPid, "denied:spectate", "rank target=#" .. tostring(targetPid))
            return false, "target #" .. tostring(targetPid) .. " has an equal or higher rank"
        end
        if spectateTarget[actorPid] == nil and type(IsPlayerInVehicle) == "function" and IsPlayerInVehicle(actorPid) then
            return false, "leave the vehicle first"
        end
        local tx, ty, tz = GetPlayerCoords(targetPid)
        if not AdminIsFiniteNumber(tx) or not AdminIsFiniteNumber(ty) or not AdminIsFiniteNumber(tz) then
            return false, "player #" .. tostring(targetPid) .. " is not in the world"
        end
        if spectateOrigin[actorPid] == nil then
            local ox, oy, oz = GetPlayerCoords(actorPid)
            if AdminIsFiniteNumber(ox) and AdminIsFiniteNumber(oy) and AdminIsFiniteNumber(oz) then
                spectateOrigin[actorPid] = { x = ox, y = oy, z = oz }
            end
        end
        spectateTarget[actorPid] = targetPid
        SetStateBag("player:" .. tostring(actorPid), "admin:spectate", targetPid, true)
        if type(SetPlayerCoords) == "function" then
            pcall(SetPlayerCoords, actorPid, tx + 1.5, ty, tz)
        end
        TriggerClientEvent("cta:adminmenu:setSpectate", actorPid, targetPid)
        appendAudit(actorPid, "spectate", "target=#" .. tostring(targetPid))
        return true, "Spectating player #" .. tostring(targetPid) .. "."
    end

    if action == "tpwp" then
        if actorPid == nil then
            return false, "tpwp requires an in-game player"
        end
        local x = parseCoord(args[1])
        local y = parseCoord(args[2])
        local z = parseCoordZ(args[3])
        if x == nil or y == nil or z == nil then
            return false, "usage: /tpwp <x> <y> <z> (finite coordinates within +/-16000 XY, -500..5000 Z)"
        end
        if type(SetPlayerCoords) == "function" then
            pcall(SetPlayerCoords, actorPid, x, y, z)
        end
        TriggerClientEvent("cta:adminmenu:teleport", actorPid, { x = x, y = y, z = z })
        appendAudit(actorPid, "tpwp", string.format("%.1f,%.1f,%.1f", x, y, z))
        return true, string.format("Teleported to %.1f, %.1f, %.1f.", x, y, z)
    end

    if action == "heal" then
        local targetPid = parsePlayerId(args[1]) or actorPid
        if targetPid == nil then
            return false, "usage: /heal [player_id]"
        end
        if actorPid ~= nil and targetPid ~= actorPid and not canActOnTarget(actorPid, targetPid) then
            appendAudit(actorPid, "denied:heal", "rank target=#" .. tostring(targetPid))
            return false, "target #" .. tostring(targetPid) .. " has an equal or higher rank"
        end
        if exports["americasm-death-respawn"] ~= nil then
            pcall(function()
                if exports["americasm-death-respawn"]:IsDowned(targetPid) then
                    exports["americasm-death-respawn"]:RevivePlayer(0, targetPid)
                end
            end)
        end
        if type(SetPlayerHealth) == "function" then
            pcall(SetPlayerHealth, targetPid, 100.0)
        end
        TriggerClientEvent("cta:adminmenu:heal", targetPid, { by = src })
        appendAudit(src, "heal", "target=#" .. tostring(targetPid))
        return true, "Healed player #" .. tostring(targetPid) .. "."
    end

    if action == "dv" then
        if actorPid == nil then
            return false, "dv requires an in-game player"
        end
        local netId = vehicleToDelete(actorPid)
        if netId == nil then
            return false, "no vehicle within " .. tostring(math.floor(DV_NEARBY_RADIUS_M)) .. " m"
        end
        local ok, deleted = pcall(DeleteServerVehicle, netId)
        if not ok or deleted ~= true then
            appendAudit(actorPid, "dv_failed", "#" .. tostring(netId))
            return false, "vehicle could not be deleted"
        end
        TriggerClientEvent("cta:adminmenu:deleteVehicle", actorPid, { net_id = netId })
        appendAudit(actorPid, "dv", "#" .. tostring(netId))
        return true, "Deleted vehicle #" .. tostring(netId) .. "."
    end

    if action == "car" then
        if actorPid == nil then
            return false, "car requires an in-game player"
        end
        if type(lib) == "table" and type(lib.throttle) == "function" and not lib.throttle("adminmenu:car", actorPid, 2, 0.2) then
            return false, "vehicle spawn rate limit active"
        end
        local model = AdminSanitizeVehicleModel(args[1])
        if model == nil then
            return false, "usage: /car <model> (alphanumeric/underscore/dash, 2-48 chars)"
        end
        local px, py, pz = GetPlayerCoords(actorPid)
        if not AdminIsFiniteNumber(px) or not AdminIsFiniteNumber(py) or not AdminIsFiniteNumber(pz) then
            return false, "Vehicle spawn failed. Wait for your character to enter the world."
        end
        local ok, spawnedNetId = pcall(SpawnServerVehicle, model, px + 2.5, py, pz, 0.0, {
            plate = "STAFF" .. tostring(actorPid % 1000),
            persist = false,
            routing_bucket = GetPlayerRoutingBucket(actorPid),
        })
        if not ok or not AdminIsFiniteNumber(spawnedNetId) or spawnedNetId <= 0 then
            appendAudit(actorPid, "car_failed", model)
            return false, "Vehicle spawn failed. Please try again."
        end
        TriggerClientEvent("cta:adminmenu:spawnVehicle", actorPid, { model = model, net_id = spawnedNetId })
        appendAudit(actorPid, "car", model)
        return true, "Spawned admin vehicle '" .. model .. "'."
    end

    return false, "unsupported admin action"
end

local function registerStaffCommand(name)
    RegisterCommand(name, function(src, args)
        local ok, msg = executeAdminAction(src, name, args)
        notifyStaff(src, ok and msg or ("[DENIED] " .. tostring(msg)))
    end, true)
end

registerStaffCommand("noclip")
registerStaffCommand("spectate")
registerStaffCommand("tpwp")
registerStaffCommand("heal")
-- Use /admindv so americasm-vehicles remains the sole owner of player /dv (zero command collision).
RegisterCommand("admindv", function(src, args)
    local ok, msg = executeAdminAction(src, "dv", args)
    notifyStaff(src, ok and msg or ("[DENIED] " .. tostring(msg)))
end, true)
registerStaffCommand("car")

-- Client UI menu actions MUST re-verify server permissions (zero client self-elevation).
RegisterNetEvent("cta:adminmenu:action", function(action, args)
    local pid = parsePlayerId(source)
    if pid == nil or type(action) ~= "string" then
        return
    end
    if type(lib) == "table" and type(lib.throttle) == "function" and not lib.throttle("adminmenu:action", pid, 5, 1) then
        return
    end
    local ok, msg = executeAdminAction(pid, action, args)
    notifyStaff(pid, ok and msg or ("[DENIED] " .. tostring(msg)))
end)

-- Staff who die (traffic, a fall) leave noclip and spectate, so they don't respawn hidden.
AddEventHandler("playerDied", function(playerId)
    local pid = parsePlayerId(playerId) or parsePlayerId(source)
    if pid == nil then
        return
    end
    if noclipActive[pid] then
        noclipActive[pid] = nil
        SetStateBag("player:" .. tostring(pid), "admin:noclip", false, true)
        TriggerClientEvent("cta:adminmenu:setNoclip", pid, false)
        appendAudit(pid, "noclip", "off (died)")
    end
    if spectateTarget[pid] ~= nil then
        endSpectate(pid, false)
        appendAudit(pid, "spectate", "off (died)")
    end
end)

AddEventHandler("playerDropped", function(playerId)
    local pid = parsePlayerId(playerId) or parsePlayerId(source)
    if pid ~= nil then
        noclipActive[pid] = nil
        spectateTarget[pid] = nil
        spectateOrigin[pid] = nil
        for staffPid, targetPid in pairs(spectateTarget) do
            if targetPid == pid then
                endSpectate(staffPid, true)
                notifyStaff(staffPid, "Spectate stopped: player #" .. tostring(pid) .. " left.")
            end
        end
    end
end)

AddEventHandler("onResourceStop", function(resName)
    if resName == "americasm-admin-menu" then
        for pid in pairs(noclipActive) do
            SetStateBag("player:" .. tostring(pid), "admin:noclip", false, true)
            TriggerClientEvent("cta:adminmenu:setNoclip", pid, false)
        end
        for pid in pairs(spectateTarget) do
            endSpectate(pid, true)
        end
        noclipActive = {}
        spectateTarget = {}
        spectateOrigin = {}
    end
end)

exports("ExecuteAction", function(src, action, args)
    -- src == 0 means the trusted server console, but only on the real console/engine path:
    -- another resource calling this export must not borrow console rights.
    local invoker = type(GetInvokingResource) == "function" and GetInvokingResource() or nil
    if src == 0 and invoker ~= nil and invoker ~= GetCurrentResourceName() then
        return { ok = false, message = "console actions cannot be invoked by another resource" }
    end
    local ok, msg = executeAdminAction(src, action, args)
    return { ok = ok, message = msg }
end)

exports("IsNoclipActive", function(src)
    local pid = parsePlayerId(src)
    return pid ~= nil and noclipActive[pid] == true
end)

exports("GetSpectateTarget", function(src)
    local pid = parsePlayerId(src)
    return (pid ~= nil and spectateTarget[pid]) or 0
end)

exports("GetAuditLog", function()
    return auditLog
end)

AddEventHandler("onResourceStart", function(resName)
    if resName == "americasm-admin-menu" then
        GlobalState.admin_menu_addon_enabled = AdminMenuConfig.enabled
        if type(lib) == "table" and type(lib.callback) == "table" and type(lib.callback.register) == "function" then
            lib.callback.register("americasm:adminmenu:status", function(src)
                if src and src > 0 and not lib.throttle("adminmenu:status", src, 6, 2) then
                    return { ok = false, error = "rate limited" }
                end
                local allowed = requireAdminPermission(src, "admin.noclip")
                    or requireAdminPermission(src, "admin.heal")
                if not allowed then
                    return { ok = false, error = "missing admin permission" }
                end
                return {
                    ok = true,
                    players = (type(GetPlayersCount) == "function" and GetPlayersCount()) or 0,
                    noclip = noclipActive[src] == true,
                    spectateTarget = spectateTarget[src] or 0,
                    auditCount = #auditLog,
                }
            end)
        end
        print("americasm-admin-menu v2 ready (/noclip, /spectate, /tpwp, /heal, /admindv, /car, Home/End NUI menu)")
    end
end)
