-- Development only: does nothing unless the asx_livecheck convar is "1".
local enabled = GetConvar("asx_livecheck", "0") == "1"

local function log(src, msg)
    -- The server log already carries a timestamp; the sandbox has no os.date.
    print(("[asx-livecheck] player %s | %s"):format(tostring(src), msg))
end

-- The client sends its lines in batches, one line per row.
RegisterNetEvent("asx:livecheck:log", function(msg)
    if enabled then
        local n = 0
        for line in tostring(msg):sub(1, 2000):gmatch("[^\n]+") do
            n = n + 1
            if n > 20 then
                break
            end
            log(source, line:sub(1, 400))
        end
    end
end)

lib.callback.register("asx:livecheck:enabled", function()
    return enabled
end)

-- Moves the player to a spot for the next step.
lib.callback.register("asx:livecheck:tp", function(src, x, y, z, h)
    if not enabled then
        return false
    end
    return SetPlayerCoords(src, tonumber(x), tonumber(y), tonumber(z), tonumber(h)) ~= false
end)

-- Money and a boss rank so every screen has something to show.
lib.callback.register("asx:livecheck:prep", function(src)
    if not enabled then
        return false
    end
    local okMoney, e1 = ASX.core("AddMoney", src, "bank", 250000, "Live check")
    local okJob, e2 = ASX.core("SetJob", src, "police", 4)
    return { money = okMoney and true or tostring(e1), job = okJob and true or tostring(e2) }
end)

-- What a character owns, read back from the ASX resources, so a reconnect can be compared.
local remembered = {}

local function ex(res, name, ...)
    local args = { ... }
    local ok, v = pcall(function()
        return exports[res][name](table.unpack(args))
    end)
    return ok and v or nil
end

local function snapshot(src)
    local x = ASX.GetPlayerFromId(src)
    if x == nil then
        return nil
    end
    local cid = x.getCitizenId()
    local job = x.getJob() or {}
    local pockets = ex("asx-inventory", "PlayerInventoryId", src)
    local cars, trunkWater = {}, 0
    for _, v in ipairs(ex("asx-vehicles", "GetOwned", cid) or {}) do
        cars[#cars + 1] = tostring(v.plate) .. ":" .. tostring(v.state) .. "@" .. tostring(v.garage)
        trunkWater = trunkWater + (ex("asx-inventory", "GetItemCount", "trunk:" .. tostring(v.plate), "water") or 0)
    end
    table.sort(cars)
    local homes = {}
    for _, h in ipairs(ex("asx-housing", "GetHomes", cid) or {}) do
        homes[#homes + 1] = tostring(type(h) == "table" and (h.id or h.property) or h)
    end
    table.sort(homes)
    return {
        citizenid = cid,
        cash = ASX.core("GetMoney", src, "cash"),
        bank = ASX.core("GetMoney", src, "bank"),
        job = tostring(job.name) .. "/" .. tostring(job.grade),
        water = pockets and ex("asx-inventory", "GetItemCount", pockets, "water") or -1,
        trunkWater = trunkWater,
        cars = table.concat(cars, ","),
        homes = table.concat(homes, ","),
    }
end

local FIELDS = { "cash", "bank", "job", "water", "trunkWater", "cars", "homes" }

local function describe(s)
    local out = {}
    for _, k in ipairs(FIELDS) do
        out[#out + 1] = k .. "=" .. tostring(s[k])
    end
    return table.concat(out, " ")
end

lib.callback.register("asx:livecheck:remember", function(src)
    if not enabled then
        return false
    end
    local s = snapshot(src)
    if s then
        remembered[s.citizenid] = s
        log(src, "REMEMBER " .. describe(s))
    end
    return s ~= nil
end)

lib.callback.register("asx:livecheck:compare", function(src)
    if not enabled then
        return false
    end
    local now = snapshot(src)
    local before = now and remembered[now.citizenid]
    if before == nil then
        return { same = false, diff = "nothing remembered for this character" }
    end
    local diff = {}
    for _, k in ipairs(FIELDS) do
        if before[k] ~= now[k] then
            diff[#diff + 1] = ("%s %s -> %s"):format(k, tostring(before[k]), tostring(now[k]))
        end
    end
    log(src, "RECALL " .. describe(now))
    return { same = #diff == 0, diff = table.concat(diff, "; ") }
end)
