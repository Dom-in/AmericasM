-- Forwards ESX calls from community resources to asx-core, and turns ASX events into the events
-- es_extended scripts listen for.

local FORWARDED = {
    GetPlayerData = true, GetPlayerByIdentifier = true, GetPlayers = true, GetJobs = true,
    GetMoney = true, AddMoney = true, RemoveMoney = true, SetMoney = true, SetJob = true,
    GetGroup = true, GetMetadata = true, SetMetadata = true,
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
