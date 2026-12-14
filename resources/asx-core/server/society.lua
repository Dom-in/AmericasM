-- Company accounts. One per job (except unemployed). A move between a player and a company is one
-- transaction that writes both balances, both ledgers and the audit row; the CHECK on the company
-- balance refuses an overdraft even if two servers raced.

ASXSociety = {}
local balances = {} -- [society] = balance

local function ledgerStep(...)
    return ASXMoney.ledgerStep(...)
end

--- Creates missing company accounts and reads every balance. Runs once when the schema is ready.
function ASXSociety.seed()
    local now = ASX.now()
    local steps = {}
    for name in pairs(ASXConfig.jobs) do
        if name ~= ASXConfig.startingJob then
            steps[#steps + 1] = {
                query = "INSERT INTO asx_society_accounts (society, balance, updated_at) VALUES (?, 0, ?) ON DUPLICATE KEY UPDATE updated_at = VALUES(updated_at)",
                values = { name, now },
            }
        end
    end
    if #steps > 0 then
        MySQL.transaction.await(steps)
    end
    for _, row in ipairs(MySQL.query.await("SELECT society, balance FROM asx_society_accounts") or {}) do
        balances[row.society] = math.tointeger(tonumber(row.balance)) or 0
    end
end

function ASXSociety.get(name)
    return balances[name]
end

local function validSociety(name)
    return type(name) == "string" and balances[name] ~= nil
end

--- direction "in": the player pays the company. "out": the company pays the player.
function ASXSociety.move(src, society, account, amount, direction, reason, steps)
    local p = ASX.get(src)
    local n = ASXValidate.amount(amount)
    local extra = ASXMoney.extraSteps(steps)
    if p == nil then
        return false, "no character loaded"
    end
    if not validSociety(society) then
        return false, "unknown company"
    end
    if account ~= "cash" and account ~= "bank" then
        return false, "unknown account"
    end
    if n == nil then
        return false, "invalid amount"
    end
    if extra == nil or (direction ~= "in" and direction ~= "out") then
        return false, "invalid request"
    end
    return ASX.withLocks({ "char:" .. p.citizenid, "society:" .. society }, function()
        local sign = direction == "in" and -1 or 1
        local playerNew = p.accounts[account] + sign * n
        local societyNew = balances[society] - sign * n
        if playerNew < 0 then
            return false, "insufficient funds"
        end
        if societyNew < 0 then
            return false, "the company cannot afford that"
        end
        if playerNew > 1000000000000 or societyNew > 1000000000000 then
            return false, "balance limit reached"
        end
        local all = {
            { query = ("UPDATE asx_characters SET %s = %s + ? WHERE citizenid = ?"):format(account, account), values = { sign * n, p.citizenid } },
            { query = "UPDATE asx_society_accounts SET balance = balance + ?, updated_at = ? WHERE society = ?", values = { -sign * n, ASX.now(), society } },
            ASX.auditStep(direction == "in" and "society.in" or "society.out", p.citizenid, society, n, { account = account, reason = reason }),
            ledgerStep("society", society, direction == "in" and "deposit" or "withdraw", n, societyNew, p.citizenid, reason),
        }
        if account == "bank" then
            all[#all + 1] = ledgerStep("personal", p.citizenid, direction == "in" and "transfer_out" or "transfer_in", n, playerNew, society, reason)
        end
        for _, step in ipairs(extra) do
            all[#all + 1] = step
        end
        if not MySQL.transaction.await(all) then
            return false, "the bank could not process that"
        end
        p.accounts[account] = playerNew
        balances[society] = societyNew
        TriggerClientEvent("asx:setAccountMoney", p.source, { account = account, money = playerNew })
        TriggerEvent("asx:accountChanged", p.source, account, playerNew)
        TriggerEvent("asx:societyChanged", society, societyNew)
        return true, societyNew
    end)
end

--- Adds (delta > 0) or takes (delta < 0) company money that does not come from a player.
function ASXSociety.adjust(society, delta, reason)
    local d = math.tointeger(tonumber(delta))
    if not validSociety(society) then
        return false, "unknown company"
    end
    if d == nil or d == 0 or ASXValidate.amount(math.abs(d)) == nil then
        return false, "invalid amount"
    end
    return ASX.withLocks({ "society:" .. society }, function()
        local new = balances[society] + d
        if new < 0 then
            return false, "the company cannot afford that"
        end
        if new > 1000000000000 then
            return false, "balance limit reached"
        end
        local ok = MySQL.transaction.await({
            { query = "UPDATE asx_society_accounts SET balance = balance + ?, updated_at = ? WHERE society = ?", values = { d, ASX.now(), society } },
            ASX.auditStep(d > 0 and "society.add" or "society.remove", type(GetInvokingResource) == "function" and GetInvokingResource() or "asx-core", society, d, { reason = reason }),
            ledgerStep("society", society, d > 0 and "deposit" or "withdraw", math.abs(d), new, nil, reason),
        })
        if not ok then
            return false, "the bank could not process that"
        end
        balances[society] = new
        TriggerEvent("asx:societyChanged", society, new)
        return true, new
    end)
end
