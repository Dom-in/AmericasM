-- Bank and ATM requests. Every amount and every place is checked here; asx-core makes the change
-- in one transaction.

local locations = {}
for _, loc in ipairs(ASXBankingConfig.locations) do
    locations[loc.id] = loc
end

local function near(src, loc)
    local x, y, z = GetPlayerCoords(src)
    if not (tonumber(x) and tonumber(y) and tonumber(z)) then
        return false
    end
    local reach = ASXBankingConfig.interactDistance + 2.0
    local dx, dy, dz = x - loc.x, y - loc.y, z - loc.z
    return dx * dx + dy * dy + dz * dz <= reach * reach
end

local function amountOf(v)
    local n = math.tointeger(tonumber(v))
    if n == nil or n < 1 or n > 1000000000 then
        return nil
    end
    return n
end

--- The company a boss may manage, or nil.
local function companyOf(xPlayer)
    local job = xPlayer.getJob()
    if type(job) ~= "table" or not job.is_boss then
        return nil
    end
    local balance = ASX.core("GetSocietyMoney", job.name)
    if balance == nil then
        return nil
    end
    return { name = job.name, label = job.label, balance = balance }
end

local function ledger(accountId, beforeId)
    local rows = ASX.core("GetLedger", accountId, ASXBankingConfig.historyPage, tonumber(beforeId)) or {}
    local out = {}
    for i, r in ipairs(rows) do
        out[i] = {
            id = r.id, kind = r.kind, amount = r.amount, balance = r.balance_after,
            counterparty = r.counterparty, note = r.note, at = r.created_at,
        }
    end
    return out
end

local function state(src, loc)
    local xPlayer = ASX.GetPlayerFromId(src)
    local company = loc.kind == "bank" and companyOf(xPlayer) or nil
    return {
        ok = true,
        place = { id = loc.id, label = loc.label, kind = loc.kind },
        name = xPlayer.getName(),
        citizenid = xPlayer.citizenid,
        cash = ASX.core("GetMoney", src, "cash") or 0,
        bank = ASX.core("GetMoney", src, "bank") or 0,
        history = ledger(xPlayer.citizenid),
        company = company,
        companyHistory = company and ledger(company.name) or nil,
        quickAmounts = ASXBankingConfig.quickAmounts,
    }
end

--- Common checks for every request: loaded, at a known place, close enough, not spamming.
local function session(src, placeId, kindNeeded)
    if not lib.throttle("asx:banking", src, 8, 3) then
        return nil, "slow down"
    end
    local loc = locations[placeId]
    if loc == nil or ASX.GetPlayerFromId(src) == nil then
        return nil, "this machine is out of order"
    end
    if kindNeeded and loc.kind ~= kindNeeded then
        return nil, "visit a bank branch for that"
    end
    if not near(src, loc) then
        return nil, "you are too far away"
    end
    return loc
end

local function reply(src, loc, ok, err)
    if not ok then
        return { ok = false, error = err == "insufficient funds" and "not enough money" or err }
    end
    local s = state(src, loc)
    return s
end

lib.callback.register("asx:banking:open", function(src, placeId)
    local loc, err = session(src, placeId)
    if loc == nil then
        return { ok = false, error = err }
    end
    return state(src, loc)
end)

lib.callback.register("asx:banking:deposit", function(src, placeId, amount)
    local loc, err = session(src, placeId, "bank")
    local n = amountOf(amount)
    if loc == nil or n == nil then
        return { ok = false, error = err or "enter an amount" }
    end
    return reply(src, loc, ASX.core("MoveMoney", src, "cash", "bank", n, "Deposit at " .. loc.label))
end)

lib.callback.register("asx:banking:withdraw", function(src, placeId, amount)
    local loc, err = session(src, placeId)
    local n = amountOf(amount)
    if loc == nil or n == nil then
        return { ok = false, error = err or "enter an amount" }
    end
    return reply(src, loc, ASX.core("MoveMoney", src, "bank", "cash", n, "Withdrawal at " .. loc.label))
end)

--- Transfer to a citizen id, or to an online player's server id.
lib.callback.register("asx:banking:transfer", function(src, placeId, target, amount, note)
    local loc, err = session(src, placeId)
    local n = amountOf(amount)
    if loc == nil or n == nil then
        return { ok = false, error = err or "enter an amount" }
    end
    local citizenid
    -- Citizen ids are 8 letters or digits (they can start with a digit); server ids are short numbers.
    if type(target) == "string" and #target == 8 and target:match("^[%u%d]+$") then
        citizenid = target
    else
        local other = ASX.GetPlayerFromId(tonumber(target) or -1)
        citizenid = other and other.citizenid or nil
    end
    if citizenid == nil then
        return { ok = false, error = "no account with that number" }
    end
    note = type(note) == "string" and note:gsub("[%c]", ""):sub(1, 64) or nil
    return reply(src, loc, ASX.core("TransferMoney", src, citizenid, "bank", n, note ~= "" and note or "Transfer"))
end)

lib.callback.register("asx:banking:history", function(src, placeId, account, beforeId)
    local loc, err = session(src, placeId)
    if loc == nil then
        return { ok = false, error = err }
    end
    local xPlayer = ASX.GetPlayerFromId(src)
    local id = xPlayer.citizenid
    if account == "company" then
        local company = loc.kind == "bank" and companyOf(xPlayer) or nil
        if company == nil then
            return { ok = false, error = "not allowed" }
        end
        id = company.name
    end
    return { ok = true, history = ledger(id, beforeId) }
end)

lib.callback.register("asx:banking:company", function(src, placeId, direction, amount)
    local loc, err = session(src, placeId, "bank")
    local n = amountOf(amount)
    if loc == nil or n == nil then
        return { ok = false, error = err or "enter an amount" }
    end
    local company = companyOf(ASX.GetPlayerFromId(src))
    if company == nil then
        return { ok = false, error = "only the boss can do that" }
    end
    local name = direction == "deposit" and "SocietyDeposit" or direction == "withdraw" and "SocietyWithdraw" or nil
    if name == nil then
        return { ok = false, error = "invalid request" }
    end
    return reply(src, loc, ASX.core(name, src, company.name, "bank", n, (direction == "deposit" and "Deposit by " or "Withdrawal by ") .. ASX.GetPlayerFromId(src).getName()))
end)
