-- ASX for other resources: `[imports] shared = ["@asx-core/imports.lua"]` (with asx-core in
-- dependencies) builds the ASX table and xPlayer objects inside the importing resource. Objects
-- cannot cross resources, so every xPlayer method calls a plain-value asx-core export.

if ASX ~= nil and ASX.__imports then
    return
end

local RES = GetCurrentResourceName()
local IS_SERVER = type(RegisterServerCallback) == "function"

ASX = ASX or {}
ASX.__imports = true

--- Calls an asx-core export (directly inside asx-core itself). Exports that answer with a
--- { ok, value, error } result come back as `ok, value` or `false, error`.
local function core(name, ...)
    if RES == "asx-core" then
        return ASXExports[name](...)
    end
    local r = exports["asx-core"][name](...)
    if type(r) == "table" and type(r.ok) == "boolean" and (r.value ~= nil or r.error ~= nil or r.ok) then
        if r.ok then
            return true, r.value
        end
        return false, r.error
    end
    return r
end
ASX.core = core

local ACCOUNT_LABELS = { cash = "Cash", bank = "Bank", black_money = "Dirty Money" }

-- Big replies --------------------------------------------------------------------------------
-- One engine event or callback reply carries at most 900 bytes. A bigger ASX reply or asx:*
-- event is replaced by a small marker; the client then fetches the parts one request at a time
-- from "asx:wire:<resource>". Each part is a list of { path, value } entries in the engine's own
-- format, so the client only writes them into a table and never parses text.
-- Parts aim well under the limit: the reply adds its own request id and flag, and a part that
-- is refused for size comes back as an error instead of the part.
local WIRE_LIMIT = 600
local WIRE_EVENT = "asx:wire:" .. RES
-- Parts are pushed to the client on this event before the reply or event they belong to. The
-- server sends a player's events in order, so the parts are there when the marker arrives;
-- fetching a part with a request is only the fallback.
local PART_EVENT = "asx:wire:part"

--- Bytes the engine needs for a value: tag, 8-byte numbers, length-prefixed strings and keys.
local function wireSize(v)
    local t = type(v)
    if t == "number" then
        return 9
    elseif t == "string" then
        return 5 + #v
    elseif t == "boolean" then
        return 2
    elseif t ~= "table" then
        return 1
    end
    local n, size = 0, 5
    for _ in pairs(v) do
        n = n + 1
    end
    local isList = n == #v
    for k, x in pairs(v) do
        size = size + wireSize(x) + (isList and 0 or 4 + #tostring(k))
    end
    return size
end
ASX.WireSize = wireSize

if IS_SERVER then
    -- Split replies stay here for the fallback fetch (the last 64 are kept).
    local sent, stash = 0, {}
    local pushPart = TriggerClientEvent

    --- Every leaf as { path, value }; empty tables stay as {}; long strings go in pieces
    --- marked by a third field so the client appends them.
    local function flatten(v, path, out)
        local empty = true
        for k, x in pairs(v) do
            empty = false
            local p = table.move(path, 1, #path, 1, {})
            p[#p + 1] = k
            if type(x) == "table" then
                flatten(x, p, out)
            elseif type(x) == "string" and #x > WIRE_LIMIT // 2 then
                for i = 1, #x, WIRE_LIMIT // 2 do
                    out[#out + 1] = { p, x:sub(i, i + WIRE_LIMIT // 2 - 1), true }
                end
            else
                out[#out + 1] = { p, x }
            end
        end
        if empty and #path > 0 then
            out[#out + 1] = { path, {} }
        end
        return out
    end

    --- Returns a value that fits one reply: the value itself, or a marker whose parts the client
    --- then fetches one request at a time from WIRE_EVENT.
    local function fit(target, value)
        if type(value) ~= "table" or wireSize(value) <= WIRE_LIMIT then
            return value
        end
        local groups, group, size = {}, {}, 0
        for _, e in ipairs(flatten(value, {}, {})) do
            local s = wireSize(e)
            if size + s > WIRE_LIMIT and #group > 0 then
                groups[#groups + 1] = group
                group, size = {}, 0
            end
            group[#group + 1] = e
            size = size + s
        end
        groups[#groups + 1] = group
        sent = sent + 1
        stash[sent] = { src = math.tointeger(tonumber(target)) or -1, groups = groups, value = value }
        stash[sent - 64] = nil
        for i, g in ipairs(groups) do
            pushPart(PART_EVENT, target, RES, sent, i, g)
        end
        return { __asxParts = sent, n = #groups, from = RES }
    end

    local register = lib.callback.register
    --- A whole number from whatever the wire delivered (integer, float or text), else nil.
    local function whole(n)
        n = tonumber(n)
        return n and math.tointeger(n) or nil
    end

    register(WIRE_EVENT, function(src, id, i)
        local s, part = stash[whole(id) or -1], whole(i)
        if s == nil then
            return { __asxWireError = "unknown reply " .. tostring(id) }
        end
        if s.src ~= -1 and s.src ~= whole(src) then
            return { __asxWireError = "reply belongs to another player" }
        end
        if part == nil or s.groups[part] == nil then
            return { __asxWireError = "no part " .. tostring(i) .. " of " .. #s.groups }
        end
        return s.groups[part]
    end)

    -- For headless tests, which have a client only for the first player: a split value by id.
    exports("AsxWirePeek", function(id)
        local s = stash[tonumber(id) or -1]
        return s and s.value
    end)

    function lib.callback.register(name, handler)
        return register(name, function(src, ...)
            return fit(src, handler(src, ...))
        end)
    end

    -- Engine natives that not every server build has yet (vehicle seats, vehicle health,
    -- shot events). ASX.native(name) is the function, or nil while the engine lacks it, so a
    -- feature can say "not available on this server" instead of failing. Headless tests (export
    -- calls that come from no resource) may stand in a recording stub or hide a native.
    local engineStubs, engineCalls = {}, {}

    function ASX.native(name)
        local stub = engineStubs[name]
        if stub ~= nil then
            return stub or nil
        end
        local f = _G[name]
        return type(f) == "function" and f or nil
    end

    local function fromTest()
        return type(GetInvokingResource) ~= "function" or GetInvokingResource() == nil
    end

    -- Shots fired (engine task T-016). The event name and payload are not final, so every
    -- likely shape is read: (src, table), (table with source) or positional values. Handlers
    -- get one table { src, weapon, x, y, z, hit, victim, count }. AddEventHandler only, never
    -- RegisterNetEvent: players cannot raise it.
    ASX.SHOT_EVENT = "americasm:shotFired"
    ASX.shotsSeen = false

    local function shotOf(a, b, ...)
        local d, src
        if type(a) == "table" then
            d, src = a, a.source or a.src or a.shooter or source
        elseif type(b) == "table" then
            d, src = b, a
        else
            local w, x, y, z, hit, victim, count = b, ...
            d, src = { weapon = w, x = x, y = y, z = z, hit = hit, victim = victim, count = count }, a
        end
        local pos = type(d.pos) == "table" and d.pos or type(d.coords) == "table" and d.coords or d
        local shot = {
            src = tonumber(src),
            weapon = tonumber(d.weapon or d.weaponHash or d.weapon_hash),
            x = tonumber(pos.x or pos[1]), y = tonumber(pos.y or pos[2]), z = tonumber(pos.z or pos[3]),
            hit = d.hit == true, victim = tonumber(d.victim),
            count = math.max(1, math.min(100, math.tointeger(tonumber(d.count or d.shots) or 1) or 1)),
        }
        if shot.src == nil or shot.src <= 0 then
            return nil
        end
        return shot
    end

    --- Calls fn(shot) for every shot (burst) the engine reports.
    function ASX.onShot(fn)
        AddEventHandler(ASX.SHOT_EVENT, function(...)
            local shot = shotOf(...)
            if shot then
                ASX.shotsSeen = true
                fn(shot)
            end
        end)
    end

    --- mode "stub": records each call and returns ret; "absent": as if the engine lacked it;
    --- anything else: back to the real native.
    exports("AsxEngineStub", function(name, mode, ret)
        if not fromTest() or type(name) ~= "string" then
            return false
        end
        if mode == "stub" then
            engineStubs[name] = function(...)
                if #engineCalls < 200 then
                    engineCalls[#engineCalls + 1] = { name = name, args = { ... } }
                end
                return ret
            end
        elseif mode == "absent" then
            engineStubs[name] = false
        else
            engineStubs[name] = nil
        end
        return true
    end)

    --- Calls made to stubs since the last read, oldest first.
    exports("AsxEngineCalls", function()
        local out = engineCalls
        engineCalls = {}
        return out
    end)

    --- Raises a server-local event as the engine would (only for tests).
    exports("AsxEngineEmit", function(name, ...)
        if not fromTest() or type(name) ~= "string" then
            return false
        end
        TriggerEvent(name, ...)
        return true
    end)

    -- Only asx:* events: handlers of other names may live in resources that cannot reassemble.
    local triggerClient = TriggerClientEvent
    function TriggerClientEvent(name, target, ...)
        if type(name) == "string" and name:sub(1, 4) == "asx:" and select("#", ...) == 1 then
            return triggerClient(name, target, fit(target, (...)))
        end
        return triggerClient(name, target, ...)
    end
else
    local rawAwait = lib.callback.awaitWithTimeout or function(name, timeoutMs, ...)
        local ok, res = AwaitServerCallback(name, timeoutMs, ...)
        if not ok then
            return nil, res
        end
        return res, true
    end

    local function apply(root, entries)
        for _, e in ipairs(entries) do
            local path, x = e[1], e[2]
            if type(path) == "table" and #path > 0 then
                local t = root
                for j = 1, #path - 1 do
                    if type(t[path[j]]) ~= "table" then
                        t[path[j]] = {}
                    end
                    t = t[path[j]]
                end
                local last = path[#path]
                if e[3] then
                    t[last] = (t[last] or "") .. x
                elseif type(x) == "table" then
                    t[last] = type(t[last]) == "table" and t[last] or {}
                else
                    t[last] = x
                end
            end
        end
    end

    -- Pushed parts, by sender and id. Every ASX resource sees every part, so only the newest
    -- 64 splits of each sender are kept.
    local pushed = {}
    RegisterNetEvent(PART_EVENT, function(from, id, i, entries)
        id, i = math.tointeger(tonumber(id)), math.tointeger(tonumber(i))
        if type(from) ~= "string" or id == nil or i == nil or type(entries) ~= "table" then
            return
        end
        local bySender = pushed[from] or {}
        pushed[from] = bySender
        bySender[id] = bySender[id] or {}
        bySender[id][i] = entries
        bySender[id - 64] = nil
    end)

    -- Fallback fetches run one at a time across this resource and stay far under the server's
    -- request limit.
    local fetching = false
    local function fetch(wire, id, i)
        while fetching do
            Wait(50)
        end
        fetching = true
        ASX.wireFetches = (ASX.wireFetches or 0) + 1
        Wait(250)
        local part, err = rawAwait(wire, 5000, id, i)
        fetching = false
        return part, err
    end

    --- Turns a parts marker back into the value: pushed parts, else fetched ones.
    local function assemble(v)
        if type(v) ~= "table" or v.__asxParts == nil then
            return v
        end
        local value = {}
        local id, n = math.tointeger(tonumber(v.__asxParts)), math.tointeger(tonumber(v.n)) or 0
        -- Parts live with the resource that sent them: an asx: event from one resource reaches
        -- every resource, and each keeps its own numbering.
        local wire = type(v.from) == "string" and ("asx:wire:" .. v.from) or WIRE_EVENT
        local from = type(v.from) == "string" and v.from or RES
        local have = pushed[from] and pushed[from][id] or {}
        -- Pushed parts come before the marker; give stragglers up to 2 s.
        local deadline = os.clock() + 2
        local waited = 0
        while waited < 120 and os.clock() < deadline do
            local missing = false
            for i = 1, n do
                if have[i] == nil then
                    missing = true
                    break
                end
            end
            if not missing then
                break
            end
            Wait(0)
            waited = waited + 1
            have = pushed[from] and pushed[from][id] or have
        end
        for i = 1, n do
            local part, err = have[i], nil
            if type(part) ~= "table" then
                part, err = fetch(wire, id, i)
            end
            if type(part) ~= "table" or part.__asxWireError then
                part, err = fetch(wire, id, i)
            end
            if type(part) ~= "table" or part.__asxWireError then
                local why = type(part) == "table" and part.__asxWireError or tostring(err or part)
                ASX.lastWireError = ("part %d of %d: %s"):format(i, n, why)
                print(("[%s] reply %s did not arrive in full: %s"):format(RES, tostring(id), ASX.lastWireError))
                return nil
            end
            apply(value, part)
        end
        return value
    end
    ASX.AssembleReply = assemble

    local function whole(res, info)
        if type(res) == "table" and res.__asxParts ~= nil then
            res = assemble(res)
            if res == nil then
                return nil, "the reply did not arrive in full (" .. tostring(ASX.lastWireError) .. ")"
            end
        end
        return res, info
    end
    if lib.callback.awaitWithTimeout then
        local awaitWithTimeout = lib.callback.awaitWithTimeout
        function lib.callback.awaitWithTimeout(name, timeoutMs, ...)
            return whole(awaitWithTimeout(name, timeoutMs, ...))
        end
    else
        local await = lib.callback.await
        function lib.callback.await(name, ...)
            return whole(await(name, ...))
        end
    end
    local trigger = lib.callback.trigger
    function lib.callback.trigger(name, cb, ...)
        return trigger(name, function(ok, res)
            if type(res) == "table" and res.__asxParts ~= nil then
                CreateThread(function()
                    local value = assemble(res)
                    cb(ok and value ~= nil, value)
                end)
                return
            end
            cb(ok, res)
        end, ...)
    end

    -- A split event is handled once its parts are in. Small events that arrive meanwhile run
    -- first; the client state handlers below check what they update exists.
    local registerNet = RegisterNetEvent
    function RegisterNetEvent(name, handler)
        if type(handler) ~= "function" then
            return registerNet(name, handler)
        end
        return registerNet(name, function(first, ...)
            if type(first) == "table" and first.__asxParts ~= nil then
                local rest = table.pack(...)
                local src = source
                CreateThread(function()
                    local value = assemble(first)
                    if value ~= nil then
                        source = src
                        handler(value, table.unpack(rest, 1, rest.n))
                    end
                end)
                return
            end
            return handler(first, ...)
        end)
    end
end

if IS_SERVER then
    -- xPlayer --------------------------------------------------------------------------------

    local function reply(src, msg, kind)
        if src == 0 then
            print("[" .. RES .. "] " .. msg)
        else
            TriggerClientEvent("cta:lib:notify", src, msg)
        end
    end
    ASX.Notify = reply

    local function newPlayer(data)
        local src = data.source
        local x = {
            source = src,
            playerId = src,
            identifier = data.identifier,
            citizenid = data.citizenid,
            name = data.name,
        }
        -- Methods work both as x.fn(...) and x:fn(...).
        local function method(fn)
            return function(first, ...)
                if first == x then
                    return fn(...)
                end
                return fn(first, ...)
            end
        end
        local function data_()
            return core("GetPlayerData", src) or data
        end
        x.getData = method(data_)
        x.getIdentifier = method(function() return data.identifier end)
        x.getCitizenId = method(function() return data.citizenid end)
        x.getName = method(function() return data.name end)
        x.getAccount = method(function(account)
            local money = core("GetMoney", src, account)
            return money and { name = account, money = money, label = ACCOUNT_LABELS[account] } or nil
        end)
        x.getAccounts = method(function()
            local d, out = data_(), {}
            for _, a in ipairs({ "cash", "bank", "black_money" }) do
                out[#out + 1] = { name = a, money = d.accounts[a], label = ACCOUNT_LABELS[a] }
            end
            return out
        end)
        x.getMoney = method(function() return core("GetMoney", src, "cash") or 0 end)
        x.addMoney = method(function(n, reason) return core("AddMoney", src, "cash", n, reason) end)
        x.removeMoney = method(function(n, reason) return core("RemoveMoney", src, "cash", n, reason) end)
        x.setMoney = method(function(n, reason) return core("SetMoney", src, "cash", n, reason) end)
        x.addAccountMoney = method(function(a, n, reason) return core("AddMoney", src, a, n, reason) end)
        x.removeAccountMoney = method(function(a, n, reason) return core("RemoveMoney", src, a, n, reason) end)
        x.setAccountMoney = method(function(a, n, reason) return core("SetMoney", src, a, n, reason) end)
        x.getJob = method(function() return data_().job end)
        x.setJob = method(function(name, grade) return core("SetJob", src, name, grade) end)
        x.setDuty = method(function(on) return core("SetDuty", src, on) end)
        x.getGroup = method(function() return core("GetGroup", src) end)
        x.hasGroup = method(function(g) return core("HasGroup", src, g) end)
        x.isAllowed = method(function(perm) return core("IsAllowed", src, perm) end)
        x.getMeta = method(function(key) return core("GetMetadata", src, key) end)
        x.setMeta = method(function(key, value) return core("SetMetadata", src, key, value) end)
        x.getCoords = method(function()
            local px, py, pz = GetPlayerCoords(src)
            return { x = px, y = py, z = pz }
        end)
        x.triggerEvent = method(function(name, ...) TriggerClientEvent(name, src, ...) end)
        x.showNotification = method(function(msg) reply(src, tostring(msg)) end)
        x.kick = method(function(reason) DropPlayer(src, reason or "Kicked") end)
        return x
    end

    function ASX.GetPlayerFromId(src)
        local d = core("GetPlayerData", src)
        return d and newPlayer(d) or nil
    end

    function ASX.GetPlayerFromCitizenId(citizenid)
        local d = core("GetPlayerByCitizenId", citizenid)
        return d and newPlayer(d) or nil
    end

    function ASX.GetPlayerFromIdentifier(identifier)
        local d = core("GetPlayerByIdentifier", identifier)
        return d and newPlayer(d) or nil
    end

    function ASX.GetExtendedPlayers(key, value)
        local out = {}
        for i, d in ipairs(core("GetPlayers", key, value) or {}) do
            out[i] = newPlayer(d)
        end
        return out
    end

    function ASX.GetJobs()
        return core("GetJobs")
    end

    -- Callbacks ------------------------------------------------------------------------------

    --- cb(source, respond, ...): call respond(...) before returning. Rate limited per player.
    function ASX.RegisterServerCallback(name, cb)
        return lib.callback.register(name, function(src, ...)
            if not lib.throttle("asxcb:" .. name, src, 10, 5) then
                return nil
            end
            local out = nil
            cb(src, function(...)
                out = table.pack(...)
            end, ...)
            if out == nil or out.n <= 1 then
                return out and out[1]
            end
            return { __asxMulti = true, n = out.n, values = { table.unpack(out, 1, out.n) } }
        end)
    end

    -- Commands -------------------------------------------------------------------------------

    local function allowed(src, group)
        if type(group) ~= "table" then
            group = { group or "user" }
        end
        for _, g in ipairs(group) do
            if core("HasGroup", src, g) then
                return true
            end
        end
        return false
    end

    local function parseArgs(src, spec, args)
        local out = {}
        for i, a in ipairs(spec) do
            local raw = args[i]
            local value
            if a.type == "merge" then
                value = (#args >= i) and table.concat(args, " ", i) or nil
            elseif raw == nil then
                value = nil
            elseif a.type == "number" then
                value = tonumber(raw)
            elseif a.type == "player" then
                local id = raw == "me" and src or tonumber(raw)
                value = id and ASX.GetPlayerFromId(id) or nil
            elseif a.type == "account" then
                value = ACCOUNT_LABELS[raw] and raw or nil
            else
                value = raw
            end
            if value == nil and not a.optional then
                return nil, ("Invalid or missing argument: %s%s"):format(a.name, a.help and (" (" .. a.help .. ")") or "")
            end
            out[a.name] = value
        end
        return out
    end

    --- ASX.RegisterCommand(name | names, group | groups, cb(xPlayer, args, showError), allowConsole,
    --- { help, arguments = { { name, help, type = number|string|player|account|merge, optional } } })
    function ASX.RegisterCommand(names, group, cb, allowConsole, suggestion)
        if type(names) ~= "table" then
            names = { names }
        end
        local spec = (type(suggestion) == "table" and suggestion.arguments) or {}
        for _, name in ipairs(names) do
            RegisterCommand(name, function(src, args)
                src = tonumber(src) or 0
                local function showError(msg)
                    reply(src, "/" .. name .. ": " .. tostring(msg))
                end
                if src == 0 then
                    if not allowConsole then
                        return showError("not available from the console")
                    end
                elseif not lib.throttle("asxcmd:" .. name, src, 5, 2) then
                    return
                elseif not allowed(src, group) then
                    return showError("you are not allowed to use this command")
                end
                local parsed, err = parseArgs(src, spec, args or {})
                if not parsed then
                    return showError(err)
                end
                local xPlayer = src > 0 and ASX.GetPlayerFromId(src) or nil
                local ok, e = pcall(cb, xPlayer, parsed, showError)
                if not ok then
                    print(("[%s] command /%s failed: %s"):format(RES, name, tostring(e)))
                    showError("something went wrong")
                end
            end, false)
        end
    end

    -- Usable items ---------------------------------------------------------------------------

    local usableHandlers = {}

    function ASX.RegisterUsableItem(item, cb)
        usableHandlers[item] = cb
        return core("RegisterUsableItem", item)
    end

    AddEventHandler("asx:internal:useItem", function(owner, src, item, slotData)
        if owner ~= RES or (source ~= nil and source ~= 0 and source ~= "") then
            return
        end
        local cb = usableHandlers[item]
        if cb then
            local ok, err = pcall(cb, src, item, slotData)
            if not ok then
                print(("[%s] usable item %s failed: %s"):format(RES, item, tostring(err)))
            end
        end
    end)
else
    -- Client ---------------------------------------------------------------------------------

    ASX.PlayerData = ASX.PlayerData or nil
    ASX.PlayerLoaded = ASX.PlayerLoaded or false

    function ASX.GetPlayerData()
        return ASX.PlayerData
    end

    function ASX.IsPlayerLoaded()
        return ASX.PlayerLoaded
    end

    function ASX.TriggerServerCallback(name, cb, ...)
        return lib.callback.trigger(name, function(ok, res)
            if not ok or type(cb) ~= "function" then
                return
            end
            if type(res) == "table" and res.__asxMulti then
                cb(table.unpack(res.values, 1, res.n))
            else
                cb(res)
            end
        end, ...)
    end

    RegisterNetEvent("asx:playerLoaded", function(data)
        ASX.PlayerData, ASX.PlayerLoaded = data, true
    end)
    RegisterNetEvent("asx:playerLogout", function()
        ASX.PlayerData, ASX.PlayerLoaded = nil, false
    end)
    RegisterNetEvent("asx:setAccountMoney", function(acc)
        if ASX.PlayerData and type(ASX.PlayerData.accounts) == "table" and type(acc) == "table" and ACCOUNT_LABELS[acc.account] then
            ASX.PlayerData.accounts[acc.account] = acc.money
        end
    end)
    RegisterNetEvent("asx:setJob", function(job)
        if ASX.PlayerData and type(job) == "table" then
            ASX.PlayerData.job = job
        end
    end)
    RegisterNetEvent("asx:setMetadata", function(key, value)
        if ASX.PlayerData and type(ASX.PlayerData.metadata) == "table" and type(key) == "string" then
            ASX.PlayerData.metadata[key] = value
        end
    end)
end
