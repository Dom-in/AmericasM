-- Client-side economy balance HUD tracker & Flat Industrial Bank/ATM lib.target zones (V2).

local clientBalances = {
    cash = EconomyConfig.startingAccounts.cash,
    bank = EconomyConfig.startingAccounts.bank,
}
local bankBlips = {}
local bankZoneIds = {}

local function notifyEconomy(title, desc, kind)
    if type(lib) == "table" and type(lib.notify) == "function" then
        lib.notify({ title = title, description = desc, type = kind or "info" })
    elseif ShowNotification then
        ShowNotification(tostring(desc))
    end
end

local function openBankMenu(bankLabel)
    if type(lib) ~= "table" or type(lib.registerContext) ~= "function" then
        return
    end
    lib.registerContext({
        id = "americasm_bank_atm",
        title = tostring(bankLabel or "Harbor Bank & ATM"),
        options = {
            {
                title = string.format("Cash Balance: %s%d", EconomyConfig.currencySymbol, clientBalances.cash or 0),
                description = "On-hand cash balance",
                disabled = true,
            },
            {
                title = string.format("Bank Balance: %s%d", EconomyConfig.currencySymbol, clientBalances.bank or 0),
                description = "Server-authoritative bank ledger",
                disabled = true,
            },
            {
                title = "Wire Transfer (Bank)",
                description = "Transfer funds to another online player ID",
                onSelect = function()
                    lib.inputDialog("Bank Wire Transfer", {
                        { type = "number", label = "Recipient Player ID", default = 1 },
                        { type = "number", label = "Amount ($)", default = 100 },
                    }, function(values)
                        if type(values) == "table" and values[1] and values[2] then
                            lib.callback.trigger("americasm:economy:transfer", function(ok, res)
                                if ok and type(res) == "table" and res.ok then
                                    notifyEconomy("Bank", tostring(res.message or "Transfer completed."), "success")
                                else
                                    local err = (type(res) == "table" and res.message) or tostring(res or "Transfer denied")
                                    notifyEconomy("Bank", err, "error")
                                end
                            end, tonumber(values[1]), "bank", tonumber(values[2]))
                        end
                    end)
                end,
            },
        },
    })
    lib.showContext("americasm_bank_atm")
end

local function registerBankZones()
    if type(lib) ~= "table" or type(EconomyConfig.banks) ~= "table" then
        return
    end
    for i = 1, #EconomyConfig.banks do
        local b = EconomyConfig.banks[i]
        if type(lib.blips) == "table" and type(lib.blips.add) == "function" then
            bankBlips[#bankBlips + 1] = lib.blips.add({ x = b.x, y = b.y, z = b.z, label = b.label })
        end
        if type(lib.target) == "table" and type(lib.target.addSphereZone) == "function" then
            local zid = lib.target.addSphereZone({
                coords = { x = b.x, y = b.y, z = b.z },
                radius = b.radius or 2.2,
                distance = 3.0,
                label = b.label,
                drawMarker = true,
                prompt = "[E] " .. b.label,
                options = {
                    {
                        name = "open_bank",
                        label = "Access " .. b.label,
                        onSelect = function()
                            openBankMenu(b.label)
                        end,
                    },
                },
            })
            if zid ~= nil then
                bankZoneIds[#bankZoneIds + 1] = zid
            end
        end
    end
end

RegisterNetEvent("cta:economy:updated", function(account, balance)
    local acct = NormalizeAccountName(account)
    if acct == nil then
        return
    end
    local prev = clientBalances[acct]
    local nextVal = tonumber(balance) or 0
    clientBalances[acct] = nextVal
    if prev ~= nil and prev ~= nextVal then
        local delta = nextVal - prev
        local sign = delta >= 0 and "+" or "-"
        notifyEconomy(
            "Economy",
            string.format(
                "%s: %s%s%d (Total: %s%d)",
                acct,
                sign,
                EconomyConfig.currencySymbol,
                math.abs(delta),
                EconomyConfig.currencySymbol,
                nextVal
            ),
            delta >= 0 and "success" or "info"
        )
    end
end)

exports("GetClientBalance", function(account)
    local acct = NormalizeAccountName(account or "cash")
    if acct == nil then
        return 0
    end
    return clientBalances[acct] or 0
end)

AddEventHandler("onResourceStart", function(resName)
    if resName == "americasm-economy" then
        registerBankZones()
        print("americasm-economy client v2 HUD & Bank/ATM zones ready")
    end
end)

AddEventHandler("onResourceStop", function(resName)
    if resName == "americasm-economy" then
        for i = 1, #bankBlips do
            if bankBlips[i] and type(bankBlips[i].remove) == "function" then
                pcall(function() bankBlips[i]:remove() end)
            end
        end
        bankBlips = {}
        if type(lib) == "table" and type(lib.target) == "table" and type(lib.target.removeZone) == "function" then
            for i = 1, #bankZoneIds do
                pcall(lib.target.removeZone, bankZoneIds[i])
            end
        end
        bankZoneIds = {}
        if type(lib) == "table" then
            if type(lib.getOpenContextMenu) == "function" and lib.getOpenContextMenu() == "americasm_bank_atm" then
                pcall(lib.hideContext, false)
            end
            if type(lib.closeInputDialog) == "function" then
                pcall(lib.closeInputDialog)
            end
        end
    end
end)
