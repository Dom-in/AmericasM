-- Money. Every change is one transaction that writes the balance, the bank ledger row (bank only)
-- and the audit row; memory and the client hear about it only after the commit.

ASXMoney = {}

local function ledgerStep(kind, accountId, txKind, amount, balanceAfter, counterparty, note)
    return {
        query = "INSERT INTO asx_bank_transactions (account_kind, account_id, kind, amount, balance_after, counterparty, note, created_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
        values = { kind, accountId, txKind, amount, balanceAfter, counterparty, note and tostring(note):sub(1, 128) or nil, ASX.now() },
    }
end
ASXMoney.ledgerStep = ledgerStep

local function notify(p, account)
    TriggerClientEvent("asx:setAccountMoney", p.source, { account = account, money = p.accounts[account] })
    TriggerEvent("asx:accountChanged", p.source, account, p.accounts[account])
end

local function actorOf()
    local invoker = type(GetInvokingResource) == "function" and GetInvokingResource() or nil
    return invoker or GetCurrentResourceName()
end

--- Applies delta (may be negative) to one account of a loaded player.
local function change(p, account, delta, action, reason, extra)
    local new = p.accounts[account] + delta
    if new < 0 then
        return false, "insufficient funds"
    end
    if new > 1000000000000 then
        return false, "balance limit reached"
    end
    local steps = {
        { query = ("UPDATE asx_characters SET %s = %s + ? WHERE citizenid = ?"):format(account, account), values = { delta, p.citizenid } },
        ASX.auditStep(action, actorOf(), p.citizenid, delta, { account = account, reason = reason, balance = new }),
    }
    for _, step in ipairs(extra or {}) do
        steps[#steps + 1] = step
    end
    if account == "bank" and delta ~= 0 then
        steps[#steps + 1] = ledgerStep("personal", p.citizenid, delta > 0 and "deposit" or "withdraw", math.abs(delta), new, nil, reason)
    end
    if not MySQL.transaction.await(steps) then
        return false, "the bank could not process that"
    end
    p.accounts[account] = new
    notify(p, account)
    return true, new
end

local function guarded(src, account, fn)
    local p = ASX.get(src)
    if p == nil then
        return false, "no character loaded"
    end
    if not ASXValidate.account(account) then
        return false, "unknown account"
    end
    return ASX.withLocks({ "char:" .. p.citizenid }, fn, p)
end

function ASXMoney.add(src, account, amount, reason)
    local n = ASXValidate.amount(amount)
    if n == nil then
        return false, "invalid amount"
    end
    return guarded(src, account, function(p)
        return change(p, account, n, "money.add", reason)
    end)
end

function ASXMoney.remove(src, account, amount, reason)
    local n = ASXValidate.amount(amount)
    if n == nil then
        return false, "invalid amount"
    end
    return guarded(src, account, function(p)
        return change(p, account, -n, "money.remove", reason)
    end)
end

function ASXMoney.set(src, account, amount, reason)
    local n = ASXValidate.amount(amount, 0)
    if n == nil then
        return false, "invalid amount"
    end
    return guarded(src, account, function(p)
        local delta = n - p.accounts[account]
        if delta == 0 then
            return true, n
        end
        return change(p, account, delta, "money.set", reason)
    end)
end

-- Statements another ASX resource may add to the transaction of a money change: item changes
-- for sales, invoice status for payments.
local ITEM_STATEMENTS = {
    "INSERT INTO asx_inventory ", "UPDATE asx_inventory ", "DELETE FROM asx_inventory ",
    "INSERT INTO asx_stashes ", "UPDATE asx_stashes ", "DELETE FROM asx_stashes ",
    "UPDATE asx_invoices ",
    "INSERT INTO asx_vehicles ", "UPDATE asx_vehicles ",
    "INSERT INTO asx_properties ", "UPDATE asx_properties ", "INSERT INTO asx_property_keys ",
}

local itemStep
function ASXMoney.extraSteps(steps)
    if steps == nil then
        return {}
    end
    if type(steps) ~= "table" or #steps > 16 then
        return nil
    end
    local out = {}
    for i, step in ipairs(steps) do
        out[i] = itemStep(step)
        if out[i] == nil then
            return nil
        end
    end
    return out
end

function itemStep(step)
    if type(step) ~= "table" or type(step.query) ~= "string" or #step.query > 1024 then
        return nil
    end
    if step.query:find(";", 1, true) or (step.values ~= nil and type(step.values) ~= "table") then
        return nil
    end
    for _, prefix in ipairs(ITEM_STATEMENTS) do
        if step.query:sub(1, #prefix) == prefix then
            return { query = step.query, values = step.values or {} }
        end
    end
    return nil
end

--- Changes one account by delta (negative pays, positive is paid) and writes the given item
--- statements in the same transaction: a shop sale either moves both money and items or neither.
function ASXMoney.changeWith(src, account, delta, reason, steps)
    local d = math.tointeger(tonumber(delta))
    if d == nil or d == 0 or ASXValidate.amount(math.abs(d)) == nil then
        return false, "invalid amount"
    end
    local extra = type(steps) == "table" and ASXMoney.extraSteps(steps) or nil
    if extra == nil then
        return false, "invalid item change"
    end
    return guarded(src, account, function(p)
        return change(p, account, d, d < 0 and "money.spend" or "money.earn", reason, extra)
    end)
end

--- Moves money between two accounts of the same player (cash to bank is a deposit).
function ASXMoney.move(src, from, to, amount, reason)
    local n = ASXValidate.amount(amount)
    if n == nil then
        return false, "invalid amount"
    end
    if from == to or not ASXValidate.account(from) or not ASXValidate.account(to) then
        return false, "unknown account"
    end
    return guarded(src, from, function(p)
        local fromNew, toNew = p.accounts[from] - n, p.accounts[to] + n
        if fromNew < 0 then
            return false, "insufficient funds"
        end
        if toNew > 1000000000000 then
            return false, "balance limit reached"
        end
        local steps = {
            { query = ("UPDATE asx_characters SET %s = %s - ?, %s = %s + ? WHERE citizenid = ?"):format(from, from, to, to), values = { n, n, p.citizenid } },
            ASX.auditStep("money.move", actorOf(), p.citizenid, n, { from = from, to = to, reason = reason }),
        }
        if from == "bank" or to == "bank" then
            steps[#steps + 1] = ledgerStep("personal", p.citizenid, to == "bank" and "deposit" or "withdraw", n, to == "bank" and toNew or fromNew, nil, reason)
        end
        if not MySQL.transaction.await(steps) then
            return false, "the bank could not process that"
        end
        p.accounts[from], p.accounts[to] = fromNew, toNew
        notify(p, from)
        notify(p, to)
        return true, p.accounts.bank
    end)
end

--- Moves money from a loaded player to any character, online or not, in one transaction.
function ASXMoney.transfer(fromSrc, toCitizenId, account, amount, reason, steps)
    local from = ASX.get(fromSrc)
    local n = ASXValidate.amount(amount)
    local extra = ASXMoney.extraSteps(steps)
    if extra == nil then
        return false, "invalid item change"
    end
    if from == nil then
        return false, "no character loaded"
    end
    if not ASXValidate.account(account) then
        return false, "unknown account"
    end
    if n == nil then
        return false, "invalid amount"
    end
    if type(toCitizenId) ~= "string" or #toCitizenId > 12 or toCitizenId == from.citizenid then
        return false, "invalid recipient"
    end
    return ASX.withLocks({ "char:" .. from.citizenid, "char:" .. toCitizenId }, function()
        if from.accounts[account] < n then
            return false, "insufficient funds"
        end
        local toSrc = ASX.byCitizen[toCitizenId]
        local to = toSrc and ASX.players[toSrc]
        local toBalance
        if to then
            toBalance = to.accounts[account]
        else
            local row = MySQL.single.await(("SELECT %s AS balance FROM asx_characters WHERE citizenid = ?"):format(account), { toCitizenId })
            if row == nil then
                return false, "invalid recipient"
            end
            toBalance = tonumber(row.balance) or 0
        end
        local fromNew, toNew = from.accounts[account] - n, toBalance + n
        if toNew > 1000000000000 then
            return false, "recipient balance limit reached"
        end
        local steps = {
            { query = ("UPDATE asx_characters SET %s = %s - ? WHERE citizenid = ?"):format(account, account), values = { n, from.citizenid } },
            { query = ("UPDATE asx_characters SET %s = %s + ? WHERE citizenid = ?"):format(account, account), values = { n, toCitizenId } },
            ASX.auditStep("money.transfer", from.citizenid, toCitizenId, n, { account = account, reason = reason }),
        }
        for _, step in ipairs(extra) do
            steps[#steps + 1] = step
        end
        if account == "bank" then
            steps[#steps + 1] = ledgerStep("personal", from.citizenid, "transfer_out", n, fromNew, toCitizenId, reason)
            steps[#steps + 1] = ledgerStep("personal", toCitizenId, "transfer_in", n, toNew, from.citizenid, reason)
        end
        if not MySQL.transaction.await(steps) then
            return false, "the bank could not process that"
        end
        from.accounts[account] = fromNew
        notify(from, account)
        if to then
            to.accounts[account] = toNew
            notify(to, account)
        end
        return true, fromNew
    end)
end
