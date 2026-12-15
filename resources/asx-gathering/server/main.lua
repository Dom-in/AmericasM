-- One try at a time per player: start at a spot with the tool, finish after the activity's
-- seconds without walking off, get one random yield. The server keeps the clock.

local C = ASXGatheringConfig
local working = {} -- [src] = { kind, spot, at }

local function fail(text)
    return { ok = false, error = text }
end

local function spotNear(src, activity)
    local x, y, z = GetPlayerCoords(src)
    if not tonumber(x) then
        return nil
    end
    local reach = C.reach + 1.5
    for i, s in ipairs(activity.spots) do
        if (s.x - x) ^ 2 + (s.y - y) ^ 2 + (s.z - z) ^ 2 <= reach * reach then
            return i
        end
    end
end

local function roll(yields)
    local total = 0
    for _, y in ipairs(yields) do
        total = total + y.weight
    end
    local r = math.random() * total
    for _, y in ipairs(yields) do
        r = r - y.weight
        if r <= 0 then
            return y.item
        end
    end
    return yields[#yields].item
end

lib.callback.register("asx:gathering:start", function(src, kind)
    if not lib.throttle("asx:gathering", src, 6, 2) then
        return fail("slow down")
    end
    local a = C.activities[kind]
    local pockets = exports["asx-inventory"]:PlayerInventoryId(src)
    if a == nil or pockets == nil then
        return fail("not allowed")
    end
    local spot = spotNear(src, a)
    if spot == nil then
        return fail("nothing to do here")
    end
    if (tonumber(exports["asx-inventory"]:GetItemCount(pockets, a.tool)) or 0) < 1 then
        return fail("you need a " .. (ASXItems[a.tool] and ASXItems[a.tool].label:lower() or a.tool))
    end
    working[src] = { kind = kind, spot = spot, at = os.time() }
    return { ok = true, seconds = a.seconds }
end)

lib.callback.register("asx:gathering:finish", function(src)
    if not lib.throttle("asx:gathering", src, 6, 2) then
        return fail("slow down")
    end
    local w = working[src]
    working[src] = nil
    if w == nil then
        return fail("start first")
    end
    local a = C.activities[w.kind]
    if os.time() - w.at < a.seconds then
        return fail("too soon")
    end
    if spotNear(src, a) ~= w.spot then
        return fail("you walked away")
    end
    local pockets = exports["asx-inventory"]:PlayerInventoryId(src)
    if pockets == nil or (tonumber(exports["asx-inventory"]:GetItemCount(pockets, a.tool)) or 0) < 1 then
        return fail("you need the tool")
    end
    local item = roll(a.yields)
    local r = exports["asx-inventory"]:AddItem(pockets, item, 1)
    if type(r) ~= "table" or not r.ok then
        return fail(type(r) == "table" and (r.error == "too heavy" or r.error == "not enough space") and "your pockets are full" or "try again")
    end
    return { ok = true, item = item, label = ASXItems[item] and ASXItems[item].label or item }
end)

--- Sells everything of this activity the player carries to the buyer at the spot, into the bank.
lib.callback.register("asx:gathering:sell", function(src, kind)
    if not lib.throttle("asx:gathering", src, 6, 2) then
        return fail("slow down")
    end
    local a = C.activities[kind]
    local pockets = exports["asx-inventory"]:PlayerInventoryId(src)
    if a == nil or pockets == nil then
        return fail("not allowed")
    end
    if spotNear(src, a) == nil then
        return fail("the buyer is at the spot")
    end
    local earned, sold = 0, 0
    for item, price in pairs(a.buys) do
        local n = tonumber(exports["asx-inventory"]:GetItemCount(pockets, item)) or 0
        if n > 0 then
            local r = exports["asx-inventory"]:SellItem(src, item, n, n * price, "bank", a.label .. " sale")
            if type(r) == "table" and r.ok then
                earned, sold = earned + n * price, sold + n
            end
        end
    end
    if sold == 0 then
        return fail("nothing to sell")
    end
    return { ok = true, sold = sold, earned = earned }
end)

AddEventHandler("asx:playerLogout", function(src)
    working[tonumber(src) or -1] = nil
end)
AddEventHandler("playerDropped", function()
    working[tonumber(source) or -1] = nil
end)
