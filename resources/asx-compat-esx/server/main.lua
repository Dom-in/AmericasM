-- Forwards ESX calls from community resources to asx-core, and turns ASX events into the events
-- es_extended scripts listen for.

local FORWARDED = {
    GetPlayerData = true, GetPlayerByIdentifier = true, GetPlayers = true, GetJobs = true,
    GetMoney = true, AddMoney = true, RemoveMoney = true, SetMoney = true, SetJob = true,
    GetGroup = true, GetMetadata = true, SetMetadata = true, SavePlayer = true, SavePlayers = true,
    UseItem = true, IsPlayerLoaded = true,
}

--- Calls an asx-core export on behalf of an ESX-style resource. Only the calls the ESX surface
--- needs are forwarded.
function ASXCompatForward(name, ...)
    if not FORWARDED[name] then
        return nil
    end
    return exports["asx-core"][name](...)
end

exports("Call", ASXCompatForward)

local INVENTORY = {
    GetItems = true, GetInventory = true, GetItemCount = true, CanCarry = true, AddItem = true, RemoveItem = true,
}

--- Calls an asx-inventory export on behalf of an ESX-style resource; nil if it is not running.
function ASXCompatInventory(name, ...)
    if not INVENTORY[name] then
        return nil
    end
    local args = table.pack(...)
    local ok, r = pcall(function()
        return exports["asx-inventory"][name](table.unpack(args, 1, args.n))
    end)
    return ok and r or nil
end

exports("Inv", ASXCompatInventory)

local LABELS = { cash = "Cash", bank = "Bank", black_money = "Dirty Money" }
local ESX_NAME = { cash = "money", bank = "bank", black_money = "black_money" }

AddEventHandler("asx:playerLoaded", function(src, data)
    TriggerEvent("esx:playerLoaded", src, data)
    TriggerClientEvent("esx:playerLoaded", src, ESX.ToPlayerData(data))
end)

AddEventHandler("asx:playerLogout", function(src, _, reason)
    TriggerEvent("esx:playerLogout", src)
    if reason == "dropped" then
        TriggerEvent("esx:playerDropped", src)
    else
        TriggerClientEvent("esx:onPlayerLogout", src)
    end
end)

AddEventHandler("asx:setJob", function(src, job, previous)
    TriggerEvent("esx:setJob", src, job, previous)
    TriggerClientEvent("esx:setJob", src, job)
end)

AddEventHandler("asx:accountChanged", function(src, account, money)
    TriggerClientEvent("esx:setAccountMoney", src, { name = ESX_NAME[account], money = money, label = LABELS[account] })
end)

-- Self-test: exercises the ESX object for a loaded player from inside this resource.
ESX.RegisterServerCallback("asx-compat-esx:echo", function(src, respond, value)
    respond(value, src)
end)

exports("SelfTest", function(src)
    local checks, failures = 0, {}
    local function check(cond, label)
        checks = checks + 1
        if not cond then
            failures[#failures + 1] = label
        end
    end
    local obj = exports["es_extended"]:getSharedObject()
    check(obj == ESX, "exports.es_extended:getSharedObject() gives ESX")
    local viaEvent
    TriggerEvent("esx:getSharedObject", function(o)
        viaEvent = o
    end)
    check(viaEvent == ESX, "esx:getSharedObject event gives ESX")
    local x = ESX.GetPlayerFromId(src)
    check(x ~= nil, "GetPlayerFromId")
    if x == nil then
        return { ok = false, checks = checks, failures = failures }
    end
    local cash = x.getMoney()
    check(x.addMoney(25) == true and x.getMoney() == cash + 25, "addMoney")
    check(x:removeMoney(5) == true and x.getMoney() == cash + 20, "removeMoney (colon call)")
    check(x.removeMoney(10 ^ 15) == false, "removeMoney refuses an overdraft")
    check(x.getAccount("money").money == cash + 20, "money account maps to cash")
    local bank = x.getAccount("bank").money
    check(x.addAccountMoney("bank", 50) == true and x.getAccount("bank").money == bank + 50, "addAccountMoney")
    check(#x.getAccounts() == 3, "getAccounts")
    check(x.setJob("mechanic", 1) == true and x.getJob().name == "mechanic" and x.getJob().grade_label == "Mechanic", "setJob / getJob")
    check(x.setJob("nope", 0) == false, "setJob refuses an unknown job")
    check(x.setMeta("stress", 7) == true and x.getMeta("stress") == 7, "metadata")
    x.set("foo", 1)
    check(x.get("foo") == 1, "variables")
    check(ESX.DoesJobExist("police", 4) and not ESX.DoesJobExist("police", 9), "DoesJobExist")
    local found = false
    for _, id in ipairs(ESX.GetPlayers()) do
        found = found or id == src
    end
    check(found, "GetPlayers lists the player")
    check(#ESX.GetExtendedPlayers("job", "mechanic") >= 1, "GetExtendedPlayers by job")
    check(ESX.GetPlayerFromIdentifier(x.identifier).source == src, "GetPlayerFromIdentifier")
    return { ok = #failures == 0, checks = checks, failures = failures }
end)

local usableHits = 0
ESX.RegisterUsableItem("asx_esx_test_item", function(src, item)
    if src and item == "asx_esx_test_item" then
        usableHits = usableHits + 1
    end
end)

local timeoutState = { fired = 0, cancelledFired = 0 }

exports("ParityTest", function(src, mode)
    local checks, failures = 0, {}
    local function check(cond, label)
        checks = checks + 1
        if not cond then
            failures[#failures + 1] = label
        end
    end

    if mode == "timeout_start" then
        timeoutState.fired = 0
        timeoutState.cancelledFired = 0
        local id1 = ESX.SetTimeout(50, function() timeoutState.fired = timeoutState.fired + 1 end)
        local id2 = ESX.SetTimeout(50, function() timeoutState.cancelledFired = timeoutState.cancelledFired + 1 end)
        ESX.ClearTimeout(id2)
        check(type(id1) == "number" and id1 >= 1, "SetTimeout returns id")
        check(type(id2) == "number" and id2 > id1, "SetTimeout increments id")
        check(ESX.SetTimeout(-1, function() end) == nil, "SetTimeout rejects negative ms")
        check(ESX.SetTimeout("bad", function() end) == nil, "SetTimeout rejects string ms")
        check(ESX.SetTimeout(10, "notfn") == nil, "SetTimeout rejects non-function cb")
        return { ok = #failures == 0, checks = checks, failures = failures }
    elseif mode == "timeout_check" then
        check(timeoutState.fired == 1, "SetTimeout fired once: " .. tostring(timeoutState.fired))
        check(timeoutState.cancelledFired == 0, "ClearTimeout prevented callback")
        check(usableHits >= 1, "ESX.UseItem delivered to registered handler: " .. tostring(usableHits))
        return { ok = #failures == 0, checks = checks, failures = failures }
    end

    if mode == "core" then
        -- ESX.Math
        check(ESX.Math.Round(1.567, 2) == 1.57, "Math.Round decimals")
        check(ESX.Math.Round(2.6) == 3, "Math.Round integer")
        check(ESX.Math.Round("bad") == nil, "Math.Round rejects bad input")
        check(ESX.Math.GroupDigits(1234567) == "1,234,567", "Math.GroupDigits")
        check(ESX.Math.Trim("  abc 123  ") == "abc 123", "Math.Trim")
        check(ESX.Math.Trim(123) == nil, "Math.Trim rejects non-string")

        -- ESX.Table
        check(ESX.Table.SizeOf({ a = 1, b = 2, c = 3 }) == 3, "Table.SizeOf")
        local set = ESX.Table.Set({ "x", "y" })
        check(set.x == true and set.y == true and set.z == nil, "Table.Set")
        check(ESX.Table.IndexOf({ "a", "b", "a" }, "a") == 1, "Table.IndexOf")
        check(ESX.Table.LastIndexOf({ "a", "b", "a" }, "a") == 3, "Table.LastIndexOf")
        check(ESX.Table.Find({ 2, 4, 7 }, function(v) return v > 5 end) == 7, "Table.Find")
        check(ESX.Table.FindIndex({ 2, 4, 7 }, function(v) return v > 5 end) == 3, "Table.FindIndex")
        local filt = ESX.Table.Filter({ 1, 2, 3, 4 }, function(v) return v % 2 == 0 end)
        check(#filt == 2 and filt[1] == 2 and filt[2] == 4, "Table.Filter")
        local mapped = ESX.Table.Map({ 1, 2, 3 }, function(v) return v * 10 end)
        check(#mapped == 3 and mapped[3] == 30, "Table.Map")
        local rev = ESX.Table.Reverse({ 1, 2, 3 })
        check(rev[1] == 3 and rev[3] == 1, "Table.Reverse")
        local orig = { nested = { k = 1 } }
        local cloned = ESX.Table.Clone(orig)
        cloned.nested.k = 9
        check(orig.nested.k == 1 and cloned.nested.k == 9, "Table.Clone deep copy")
        local cat = ESX.Table.Concat({ 1, 2 }, { 3, 4 })
        check(#cat == 4 and cat[4] == 4, "Table.Concat")
        check(ESX.Table.Join({ "a", "b", "c" }, "-") == "a-b-c", "Table.Join")
        local sortedKeys = {}
        for k in ESX.Table.Sort({ c = 1, a = 3, b = 2 }) do
            sortedKeys[#sortedKeys + 1] = k
        end
        check(table.concat(sortedKeys, "") == "abc", "Table.Sort")

        -- ESX.GetRandomString & ESX.DumpTable
        local rnd = ESX.GetRandomString(12)
        check(type(rnd) == "string" and #rnd == 12, "GetRandomString length")
        check(ESX.GetRandomString(0) == "" and ESX.GetRandomString("bad") == "", "GetRandomString bad args")
        local dumped = ESX.DumpTable({ a = 1, b = { c = "hi" } })
        check(type(dumped) == "string" and dumped:find("hi", 1, true) ~= nil, "DumpTable")
        local cyc = {}
        cyc.self = cyc
        check(ESX.DumpTable(cyc):find("<cycle>", 1, true) ~= nil, "DumpTable handles cycles")

        -- ESX server functions on loaded player
        local x = ESX.GetPlayerFromId(src)
        check(x ~= nil, "GetPlayerFromId loaded")
        if x == nil then
            return { ok = false, checks = checks, failures = failures }
        end
        check(ESX.GetNumPlayers() >= 1, "GetNumPlayers all")
        check(ESX.GetNumPlayers("job", x.getJob().name) >= 1, "GetNumPlayers filtered")
        check(ESX.GetNumPlayers("job", "nonexistent") == 0, "GetNumPlayers unknown job")
        check(ESX.GetIdentifier(src) == x.identifier, "GetIdentifier")
        check(ESX.GetIdentifier("bad") == nil and ESX.GetIdentifier(-1) == nil, "GetIdentifier bad args")

        -- ESX.UseItem (handler runs via cross-resource event on next tick; checked in timeout_check)
        check(ESX.UseItem(src, "asx_esx_test_item") == true, "ESX.UseItem accepts registered item")
        check(ESX.UseItem(src, "not_registered_item") == false, "ESX.UseItem refuses unregistered")
        check(ESX.UseItem("bad", "asx_esx_test_item") == false, "ESX.UseItem refuses bad src")

        -- xPlayer identity variables, minimal accounts, metadata subkeys & clearMeta, notifications, coords, playtime
        check(type(x.get("firstName")) == "string" and type(x.get("lastName")) == "string", "identity variables populated")
        check(type(x.get("dateofbirth")) == "string" and type(x.get("sex")) == "string", "dob/sex variables populated")
        local minAcc = x.getAccounts(true)
        check(type(minAcc) == "table" and minAcc.money == x.getMoney() and type(minAcc.bank) == "number" and type(minAcc.black_money) == "number", "getAccounts(true) minimal")
        check(x.setMeta("profile", "rank", 5) == true, "setMeta subkey")
        check(x.getMeta("profile", "rank") == 5, "getMeta subkey")
        check(x.setMeta("profile", "badge", "A1") == true, "setMeta second subkey")
        local sub = x.getMeta("profile", { "rank", "badge" })
        check(type(sub) == "table" and sub.rank == 5 and sub.badge == "A1", "getMeta subkey list")
        check(x.clearMeta("profile", "rank") == true and x.getMeta("profile", "rank") == nil and x.getMeta("profile", "badge") == "A1", "clearMeta subkey")
        check(x.clearMeta("profile") == true and x.getMeta("profile") == nil, "clearMeta full key")
        local c = x.updateCoords()
        check(type(c) == "table" and type(x.coords) == "table", "updateCoords")
        check(type(x.getPlayTime()) == "number" and x.getPlayTime() >= 0, "getPlayTime")
        x.showHelpNotification("Help text")
        x.showAdvancedNotification("Bank", "Alert", "Paid")
        check(true, "showHelpNotification & showAdvancedNotification")
        return { ok = #failures == 0, checks = checks, failures = failures }
    elseif mode == "items_inv" then
        local x = ESX.GetPlayerFromId(src)
        check(x ~= nil, "GetPlayerFromId for items_inv")
        if x == nil then
            return { ok = false, checks = checks, failures = failures }
        end
        -- setInventoryItem
        check(x.setInventoryItem("bread", 4) == true and x.getInventoryItem("bread").count == 4, "setInventoryItem increase")
        check(x.setInventoryItem("bread", 4) == true and x.getInventoryItem("bread").count == 4, "setInventoryItem noop")
        check(x.setInventoryItem("bread", 2) == true and x.getInventoryItem("bread").count == 2, "setInventoryItem decrease")
        check(x.setInventoryItem("bread", 0) == true and x.getInventoryItem("bread").count == 0, "setInventoryItem zero")
        check(x.setInventoryItem("bread", -1) == false, "setInventoryItem negative refused")
        check(x.setInventoryItem("bread", 1.5) == false, "setInventoryItem float refused")
        check(x.setInventoryItem("bread", "abc") == false, "setInventoryItem string refused")
        check(x.setInventoryItem("no_such_item", 1) == false, "setInventoryItem unknown refused")

        -- canSwapItem
        check(x.addInventoryItem("bread", 2) == true, "setup bread for swap")
        check(x.canSwapItem("bread", 2, "water", 2) == true, "canSwapItem valid")
        check(x.canSwapItem("bread", 5, "water", 1) == false, "canSwapItem fails when insufficient firstItem")
        check(x.canSwapItem("bread", 1, "repairkit", 20) == false, "canSwapItem fails when too heavy")
        check(x.canSwapItem("bread", 0, "water", 1) == false, "canSwapItem rejects zero")
        check(x.canSwapItem("bread", 1.5, "water", 1) == false, "canSwapItem rejects float")
        check(x.canSwapItem("bread", "abc", "water", 1) == false, "canSwapItem rejects string")
        check(x.removeInventoryItem("bread", 2) == true, "cleanup bread after swap")

        -- Strict argument validation on item methods (never coerce "abc" or nil to 1)
        local beforeBread = x.getInventoryItem("bread").count
        check(x.addInventoryItem("bread", "abc") == false, "addInventoryItem rejects string")
        check(x.addInventoryItem("bread", nil) == false, "addInventoryItem rejects nil")
        check(x.addInventoryItem("bread", 1.5) == false, "addInventoryItem rejects float")
        check(x.addInventoryItem("bread", -1) == false, "addInventoryItem rejects negative")
        check(x.addInventoryItem("bread", 0) == false, "addInventoryItem rejects zero")
        check(x.addInventoryItem(nil, 1) == false, "addInventoryItem rejects nil item")
        check(x.removeInventoryItem("bread", "abc") == false, "removeInventoryItem rejects string")
        check(x.removeInventoryItem("bread", nil) == false, "removeInventoryItem rejects nil")
        check(x.canCarryItem("bread", "abc") == false, "canCarryItem rejects string")
        check(x.canCarryItem("bread", nil) == false, "canCarryItem rejects nil")
        check(x.getInventoryItem("bread").count == beforeBread, "item count conserved on bad calls")
        return { ok = #failures == 0, checks = checks, failures = failures }
    elseif mode == "items_weapons" then
        local x = ESX.GetPlayerFromId(src)
        check(x ~= nil, "GetPlayerFromId for items_weapons")
        if x == nil then
            return { ok = false, checks = checks, failures = failures }
        end
        -- Weapon catalog queries
        local wlist = ESX.GetWeaponList()
        check(type(wlist) == "table" and #wlist >= 1, "GetWeaponList array")
        local wmap = ESX.GetWeaponList(true)
        local idx, wp = ESX.GetWeapon("WEAPON_PISTOL")
        check(type(idx) == "number" and type(wp) == "table" and wp.name == "WEAPON_PISTOL", "ESX.GetWeapon")
        check(ESX.GetWeapon("WEAPON_NOPE") == nil and ESX.GetWeapon(123) == nil, "ESX.GetWeapon bad args")
        check(ESX.GetWeaponLabel("WEAPON_PISTOL") == "Pistol", "ESX.GetWeaponLabel")
        check(ESX.GetWeaponLabel("WEAPON_NOPE") == nil, "ESX.GetWeaponLabel unknown")
        local byHash = ESX.GetWeaponFromHash(wp.hash)
        check(type(byHash) == "table" and byHash.name == "WEAPON_PISTOL" and wmap[wp.hash] ~= nil, "ESX.GetWeaponFromHash")
        check(ESX.GetWeaponFromHash("bad") == nil and ESX.GetWeaponFromHash(999999999) == nil, "ESX.GetWeaponFromHash bad args")

        -- setWeaponAmmo + getLoadout(minimal)
        check(x.addWeapon("WEAPON_PISTOL", 10) == true, "addWeapon for setWeaponAmmo")
        check(x.setWeaponAmmo("WEAPON_PISTOL", 25) == true, "setWeaponAmmo up")
        local _, winfo = x.getWeapon("WEAPON_PISTOL")
        check(winfo and winfo.ammo == 25, "ammo is 25")
        local minLoadout = x.getLoadout(true)
        check(type(minLoadout) == "table" and minLoadout.WEAPON_PISTOL and minLoadout.WEAPON_PISTOL.ammo == 25, "getLoadout(true) minimal")
        check(x.setWeaponAmmo("WEAPON_PISTOL", 5) == true, "setWeaponAmmo down")
        _, winfo = x.getWeapon("WEAPON_PISTOL")
        check(winfo and winfo.ammo == 5, "ammo is 5")
        check(x.setWeaponAmmo("WEAPON_PISTOL", 0) == true, "setWeaponAmmo zero")
        check(x.setWeaponAmmo("WEAPON_PISTOL", -5) == false, "setWeaponAmmo negative refused")
        check(x.setWeaponAmmo("WEAPON_PISTOL", 1.5) == false, "setWeaponAmmo float refused")
        check(x.removeWeapon("WEAPON_PISTOL") == true, "cleanup weapon")
        return { ok = #failures == 0, checks = checks, failures = failures }
    elseif mode == "edges" then
        -- Unloaded / invalid players
        check(ESX.GetPlayerFromId(nil) == nil, "GetPlayerFromId(nil)")
        check(ESX.GetPlayerFromId("abc") == nil, "GetPlayerFromId(string)")
        check(ESX.GetPlayerFromId(1.5) == nil, "GetPlayerFromId(float)")
        check(ESX.GetPlayerFromId(-5) == nil, "GetPlayerFromId(negative)")
        check(ESX.GetPlayerFromId(999) == nil, "GetPlayerFromId(unloaded)")
        check(ESX.GetPlayerFromIdentifier(nil) == nil, "GetPlayerFromIdentifier(nil)")
        check(ESX.GetPlayerFromIdentifier(123) == nil, "GetPlayerFromIdentifier(number)")
        check(ESX.DoesJobExist(nil, 0) == false, "DoesJobExist(nil)")
        check(ESX.DoesJobExist("police", "abc") == false, "DoesJobExist(string grade)")
        check(ESX.DoesJobExist("police", 1.5) == false, "DoesJobExist(float grade)")
        check(ESX.DoesJobExist("police", -1) == false, "DoesJobExist(negative grade)")
        check(ESX.SavePlayer(999) == false, "SavePlayer unloaded returns false")

        local x = ESX.GetPlayerFromId(src)
        if x ~= nil then
            local cash0 = x.getMoney()
            local bank0 = x.getAccount("bank").money
            local badVals = table.pack(nil, "abc", 1.5, -10, 0, 0 / 0, 1 / 0, -1 / 0, 2000000000)
            for i = 1, badVals.n do
                local bad = badVals[i]
                check(x.addMoney(bad) == false, "addMoney rejects " .. tostring(bad))
                check(x.removeMoney(bad) == false, "removeMoney rejects " .. tostring(bad))
                check(x.addAccountMoney("bank", bad) == false, "addAccountMoney rejects " .. tostring(bad))
                check(x.removeAccountMoney("bank", bad) == false, "removeAccountMoney rejects " .. tostring(bad))
            end
            check(x.setMoney(-1) == false and x.setMoney("abc") == false and x.setMoney(1.5) == false, "setMoney rejects bad args")
            check(x.addAccountMoney("gold", 10) == false, "addAccountMoney unknown account")
            check(x.getAccount("gold") == nil and x.getAccount(nil) == nil, "getAccount unknown/nil")
            check(x.setJob("police", "abc") == false and x.setJob("police", 1.5) == false and x.setJob(nil, 0) == false, "setJob rejects bad args")
            check(x.setCoords(nil) == false and x.setCoords("bad") == false and x.setCoords({ x = "a", y = 0, z = 0 }) == false and x.setCoords({ x = 0 / 0, y = 0, z = 0 }) == false, "setCoords rejects bad coords")
            local oldName = x.getName()
            x.setName(nil)
            x.setName("")
            x.setName(123)
            check(x.getName() == oldName, "setName ignores nil/empty/number")
            check(x.getMoney() == cash0 and x.getAccount("bank").money == bank0, "balances conserved after invalid calls")
        end
        return { ok = #failures == 0, checks = checks, failures = failures }
    end
    return { ok = false, checks = 0, failures = { "unknown mode: " .. tostring(mode) } }
end)
