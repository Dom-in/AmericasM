-- Development only. Runs every ASX feature through the real client-to-server path once the
-- player joins, and reports each step to the server console. "SCREEN <name>" lines mark a screen
-- that stays open for a few seconds so it can be captured.
local passed, failed = 0, 0

-- Lines go to the server in batches, about one message a second, so the check stays far below
-- the server's request rate limit.
local pending, pendingBytes = {}, 0

local function flush()
    if #pending > 0 then
        TriggerServerEvent("asx:livecheck:log", table.concat(pending, "\n"))
        pending, pendingBytes = {}, 0
    end
end

local function log(msg)
    msg = tostring(msg):sub(1, 300)
    if pendingBytes + #msg > 700 then
        flush()
    end
    pending[#pending + 1] = msg
    pendingBytes = pendingBytes + #msg + 1
end

CreateThread(function()
    while true do
        Wait(1000)
        flush()
    end
end)

local function check(name, ok, detail)
    if ok then
        passed = passed + 1
    else
        failed = failed + 1
    end
    log(("%s %s%s"):format(ok and "PASS" or "FAIL", name, detail and (" | " .. tostring(detail)) or ""))
end

local function call(name, ...)
    local res, err = lib.callback.await(name, ...)
    if res == nil then
        -- Shows why a step got no answer (for example a reply over the size limit).
        log(("NOREPLY %s | %s"):format(name, tostring(err)))
    end
    return res, err
end

local function tp(x, y, z, h)
    local ok = call("asx:livecheck:tp", x, y, z, h or 0)
    Wait(3000)
    return ok
end

local function screen(name, what, arg, seconds)
    TriggerEvent("asx:dev:screen", what, arg)
    Wait(1500)
    log("SCREEN " .. name)
    Wait((seconds or 6) * 1000)
    TriggerEvent("asx:dev:screen", "close")
    Wait(800)
end

local function pocketsSnap()
    local inv = call("asx:inventory:get")
    return type(inv) == "table" and type(inv.player) == "table" and inv.player or { slots = {} }
end

local function waterCount()
    local n = 0
    for _, it in ipairs(pocketsSnap().slots or {}) do
        if it.item == "water" then
            n = n + (it.count or 0)
        end
    end
    return n
end

local function waterSlot()
    local p = pocketsSnap()
    for _, it in ipairs(p.slots or {}) do
        if it.item == "water" then
            return p.id, it.slot
        end
    end
    return p.id, nil
end

local function run()
    log("START")
    -- 1. Character selection is open by itself on join.
    Wait(6000)
    log("SCREEN select")
    Wait(6000)

    -- 2. Identity form, then create and place the character.
    TriggerEvent("asx:identity:open", 1)
    Wait(1500)
    log("SCREEN identity")
    Wait(6000)
    local made = call("asx:identity:create", { firstname = "Avery", lastname = "Stone", dob = "1992-05-14", sex = "f", height = 172, slot = 1 })
    check("create character", type(made) == "table" and made.ok, type(made) == "table" and (made.error or made.citizenid) or made)
    if not (type(made) == "table" and made.ok) then
        return
    end
    local placed = call("asx:identity:spawn", made.spawns[1].id)
    check("place character", type(placed) == "table" and placed.ok, type(placed) == "table" and placed.error)
    Wait(4000)
    check("character loaded", ASX.IsPlayerLoaded())

    local prep = call("asx:livecheck:prep")
    check("prep money and boss rank", type(prep) == "table" and prep.money == true and prep.job == true, type(prep) == "table" and (tostring(prep.money) .. "/" .. tostring(prep.job)) or prep)
    Wait(1000)

    -- 3. Shop and inventory.
    tp(-5348.0, 3505.0, 66.8)
    local buy = call("asx:shops:buy", "downtown_market", "water", 3, "cash")
    check("shop buy 3 water", type(buy) == "table" and buy.ok, type(buy) == "table" and buy.error)
    check("water in pockets", waterCount() == 3, waterCount())
    screen("shop", "shop", "downtown_market")

    -- Hotbar: put the water in slot 1 and drink one with the slot key's request.
    local pockets, slot = waterSlot()
    if slot and slot ~= 1 then
        local mv = call("asx:inventory:move", pockets, slot, pockets, 1, nil)
        check("water to hotbar slot 1", type(mv) == "table" and mv.ok, type(mv) == "table" and mv.error)
    end
    local used = call("asx:inventory:use", 1)
    check("drink from hotbar slot 1", type(used) == "table" and used.ok, type(used) == "table" and used.error)
    check("one bottle used", waterCount() == 2, waterCount())
    screen("inventory", "inventory")

    -- 4. Bank.
    tp(-5352.0, 3476.0, 66.8)
    local dep = call("asx:banking:deposit", "harbor_central", 100)
    check("bank deposit 100", type(dep) == "table" and dep.ok, type(dep) == "table" and dep.error)
    local wd = call("asx:banking:withdraw", "harbor_central", 50)
    check("bank withdraw 50", type(wd) == "table" and wd.ok, type(wd) == "table" and wd.error)
    screen("bank", "bank", "harbor_central")

    -- 5. Bills and the boss menu.
    screen("bills", "bills")
    screen("company", "company")

    -- 6. Dealer, garage, lock, park.
    tp(-5284.2, 3466.2, 65.9)
    screen("dealer", "dealer")
    local car = call("asx:vehicles:buy", "sanchez", "bank")
    local plate = type(car) == "table" and type(car.bought) == "table" and car.bought.plate
    check("buy a motorcycle", type(car) == "table" and car.ok ~= false and plate, type(car) == "table" and (car.error or plate) or car)
    tp(-5311.0, 3414.9, 65.4, 270)
    screen("garage", "garage", "truck_route")
    local out = call("asx:garages:takeout", "truck_route", plate)
    check("take the motorcycle out", type(out) == "table" and out.ok, type(out) == "table" and out.error)
    Wait(3000)
    -- Owned cars arrive locked.
    local unlock = call("asx:vehicles:lock")
    check("unlock it", type(unlock) == "table" and unlock.ok and unlock.locked == false, type(unlock) == "table" and (unlock.error or tostring(unlock.locked)))
    local trunk = call("asx:inventory:trunk")
    check("open the trunk", type(trunk) == "table" and trunk.ok, type(trunk) == "table" and trunk.error)
    Wait(1500)
    log("SCREEN trunk")
    Wait(6000)
    local pid, ws = waterSlot()
    local put = ws and call("asx:inventory:move", pid, ws, "trunk:" .. tostring(plate), 1, 1)
    check("one water into the trunk", type(put) == "table" and put.ok, type(put) == "table" and put.error)
    TriggerEvent("asx:dev:screen", "close")
    call("asx:inventory:close")
    Wait(800)
    local lock = call("asx:vehicles:lock")
    check("lock it", type(lock) == "table" and lock.ok and lock.locked == true, type(lock) == "table" and (lock.error or tostring(lock.locked)))
    local shut = call("asx:inventory:trunk")
    check("locked trunk stays shut", type(shut) == "table" and not shut.ok, type(shut) == "table" and shut.error)
    local park = call("asx:garages:park", "truck_route")
    check("park it again", type(park) == "table" and park.ok, type(park) == "table" and park.error)

    -- 7. Apartment and its storage.
    tp(-5351.0, 3492.5, 66.8)
    local home = call("asx:housing:buy", "harbor_plaza", "hp_101", "bank")
    check("buy apartment 101", type(home) == "table" and home.ok, type(home) == "table" and home.error)
    screen("homes", "homes", "harbor_plaza")
    local st = call("asx:housing:storage", "harbor_plaza", "hp_101")
    check("open home storage", type(st) == "table" and st.ok, type(st) == "table" and st.error)
    Wait(1500)
    log("SCREEN home-storage")
    Wait(6000)
    TriggerEvent("asx:dev:screen", "close")
    Wait(800)

    -- 8. Delivery route.
    local shift = call("asx:jobs:delivery:start")
    check("start deliveries", type(shift) == "table" and shift.ok, type(shift) == "table" and shift.error)
    if type(shift) == "table" and shift.ok then
        Wait(6000)
        local s = shift.shift.stop
        tp(s.x, s.y, s.z)
        local drop = call("asx:jobs:delivery:drop")
        check("deliver to " .. s.label, type(drop) == "table" and drop.ok, type(drop) == "table" and drop.error)
        call("asx:jobs:delivery:stop")
    end

    Wait(2000)
    local kept = call("asx:livecheck:remember")
    check("state remembered for the reconnect", kept == true, kept)
    log(("DONE phase=1 passed=%d failed=%d"):format(passed, failed))
    flush()
end

-- After a reconnect: the character is still listed, loads, and owns the same things.
local function rejoin(list)
    log("START phase=2")
    Wait(4000)
    log("SCREEN select-again")
    Wait(5000)
    local me
    for _, c in ipairs(list.characters or {}) do
        if c.firstname == "Avery" and c.lastname == "Stone" then
            me = c
        end
    end
    check("character still listed", me ~= nil, #(list.characters or {}))
    if me then
        local sel = call("asx:multichar:select", me.citizenid)
        check("pick the character again", type(sel) == "table" and sel.ok, type(sel) == "table" and sel.error)
        Wait(5000)
        check("character loaded again", ASX.IsPlayerLoaded())
        local cmp = call("asx:livecheck:compare")
        check("money, job, items, trunk, car and home kept", type(cmp) == "table" and cmp.same, type(cmp) == "table" and cmp.diff or cmp)
        screen("inventory-again", "inventory")
    end
    log(("DONE phase=2 passed=%d failed=%d"):format(passed, failed))
    flush()
end

CreateThread(function()
    while type(GetLocalPlayerServerId) == "function" and GetLocalPlayerServerId() == nil do
        Wait(500)
    end
    Wait(2000)
    if call("asx:livecheck:enabled") == true then
        -- An existing Avery Stone means this is the reconnect.
        local list = call("asx:multichar:list")
        for _, c in ipairs(type(list) == "table" and list.characters or {}) do
            if c.firstname == "Avery" and c.lastname == "Stone" then
                return rejoin(list)
            end
        end
        run()
    end
end)
