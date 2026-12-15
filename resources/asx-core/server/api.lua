-- Server exports. Everything crosses resources as plain values; imports.lua rebuilds ASX and xPlayer
-- on top of these in each consuming resource. Mutating exports refuse untrusted callers.

ASXExports = {}
local E = ASXExports

local function guard(fn)
    return function(...)
        if not ASX.trustedCaller() then
            return false, "caller not allowed"
        end
        return fn(...)
    end
end

-- Players --------------------------------------------------------------------------------------

function E.GetPlayerData(src)
    return ASX.snapshot(ASX.get(src))
end

function E.GetPlayerByCitizenId(citizenid)
    local src = ASX.byCitizen[citizenid]
    return src and ASX.snapshot(ASX.players[src]) or nil
end

function E.GetPlayerByIdentifier(identifier)
    for _, p in pairs(ASX.players) do
        if p.identifier == identifier then
            return ASX.snapshot(p)
        end
    end
    return nil
end

--- Loaded players, optionally only those where key ("job", "group" or a top-level field) equals value.
function E.GetPlayers(key, value)
    local out = {}
    for _, p in pairs(ASX.players) do
        local field = p[key]
        if key == "job" then
            field = p.job.name
        end
        if key == nil or field == value then
            out[#out + 1] = ASX.snapshot(p)
        end
    end
    table.sort(out, function(a, b)
        return a.source < b.source
    end)
    return out
end

function E.IsPlayerLoaded(src)
    return ASX.get(src) ~= nil
end

-- Money ----------------------------------------------------------------------------------------

E.AddMoney = guard(ASXMoney.add)
E.RemoveMoney = guard(ASXMoney.remove)
E.SetMoney = guard(ASXMoney.set)
E.TransferMoney = guard(ASXMoney.transfer)
E.ChangeMoneyWith = guard(ASXMoney.changeWith)
E.MoveMoney = guard(ASXMoney.move)
E.GetSocietyMoney = function(society) return ASXSociety.get(society) end
E.SocietyDeposit = guard(function(src, society, account, amount, reason, steps)
    return ASXSociety.move(src, society, account, amount, "in", reason, steps)
end)
E.SocietyWithdraw = guard(function(src, society, account, amount, reason, steps)
    return ASXSociety.move(src, society, account, amount, "out", reason, steps)
end)
E.AddSocietyMoney = guard(function(society, amount, reason)
    local n = ASXValidate.amount(amount)
    if n == nil then
        return false, "invalid amount"
    end
    return ASXSociety.adjust(society, n, reason)
end)
E.RemoveSocietyMoney = guard(function(society, amount, reason)
    local n = ASXValidate.amount(amount)
    if n == nil then
        return false, "invalid amount"
    end
    return ASXSociety.adjust(society, -n, reason)
end)

--- Newest-first ledger page of a personal (citizenid) or society account: up to `limit` (max 50)
--- entries older than `beforeId`.
function E.GetLedger(accountId, limit, beforeId)
    if type(accountId) ~= "string" or #accountId > 32 then
        return {}
    end
    local n = math.min(50, math.max(1, math.tointeger(tonumber(limit)) or 20))
    local before = math.tointeger(tonumber(beforeId)) or math.maxinteger
    return MySQL.query.await(
        "SELECT id, account_kind, kind, amount, balance_after, counterparty, note, created_at FROM asx_bank_transactions WHERE account_id = ? AND id < ? ORDER BY id DESC LIMIT " .. n,
        { accountId, before }
    ) or {}
end

function E.GetMoney(src, account)
    local p = ASX.get(src)
    if p == nil or not ASXValidate.account(account) then
        return nil
    end
    return p.accounts[account]
end

-- Jobs -----------------------------------------------------------------------------------------

local function writeJob(p, job, action)
    local ok = MySQL.transaction.await({
        { query = "UPDATE asx_characters SET job = ?, job_grade = ?, job_onduty = ? WHERE citizenid = ?", values = { job.name, job.grade, job.onduty and 1 or 0, p.citizenid } },
        ASX.auditStep(action, GetInvokingResource and GetInvokingResource() or nil, p.citizenid, nil, { job = job.name, grade = job.grade, onduty = job.onduty }),
    })
    if not ok then
        return false, "could not save the job"
    end
    local previous = p.job
    p.job = job
    TriggerClientEvent("asx:setJob", p.source, ASX.snapshot(p).job)
    TriggerEvent("asx:setJob", p.source, ASX.snapshot(p).job, previous)
    return true
end

E.SetJob = guard(function(src, name, grade)
    local p = ASX.get(src)
    if p == nil then
        return false, "no character loaded"
    end
    local job = type(name) == "string" and ASXJobs.resolve(name, math.tointeger(tonumber(grade or 0)) or -1, false)
    if not job then
        return false, "unknown job or grade"
    end
    return ASX.withLocks({ "char:" .. p.citizenid }, writeJob, p, job, "job.set")
end)

--- Sets the job of any character, loaded or not (for company bosses). Offline characters are
--- changed in the database under the same character lock that loading takes.
E.SetJobByCitizenId = guard(function(citizenid, name, grade)
    if type(citizenid) ~= "string" or #citizenid > 12 then
        return false, "unknown character"
    end
    local job = type(name) == "string" and ASXJobs.resolve(name, math.tointeger(tonumber(grade or 0)) or -1, false)
    if not job then
        return false, "unknown job or grade"
    end
    local src = ASX.byCitizen[citizenid]
    if src and ASX.players[src] then
        return ASX.withLocks({ "char:" .. citizenid }, writeJob, ASX.players[src], job, "job.set")
    end
    return ASX.withLocks({ "char:" .. citizenid }, function()
        if ASX.byCitizen[citizenid] then
            return false, "busy"
        end
        local n = MySQL.update.await("UPDATE asx_characters SET job = ?, job_grade = ?, job_onduty = 0 WHERE citizenid = ?", { job.name, job.grade, citizenid })
        if (n or 0) < 1 then
            return false, "unknown character"
        end
        return true
    end)
end)

E.SetDuty = guard(function(src, onDuty)
    local p = ASX.get(src)
    if p == nil then
        return false, "no character loaded"
    end
    local job = ASXJobs.resolve(p.job.name, p.job.grade, onDuty == true)
    if job.onduty == p.job.onduty then
        return true
    end
    return ASX.withLocks({ "char:" .. p.citizenid }, writeJob, p, job, "job.duty")
end)

function E.GetJobs()
    return ASXJobs.all()
end

-- Groups and permissions -----------------------------------------------------------------------

function E.GetGroup(src)
    local p = ASX.get(src)
    if p == nil then
        return nil
    end
    p.group = ASXChars.resolveGroup(p.source)
    return p.group
end

--- True when the player's group ranks at or above `group`.
function E.HasGroup(src, group)
    local mine = E.GetGroup(src)
    local ranks = ASXConfig.groupRanks
    return mine ~= nil and ranks[group] ~= nil and ranks[mine] >= ranks[group]
end

function E.IsAllowed(src, perm)
    local pid = ASX.pid(src)
    return pid ~= nil and type(perm) == "string" and lib.isAllowed(pid, perm) == true
end

-- Metadata -------------------------------------------------------------------------------------

function E.GetMetadata(src, key)
    local p = ASX.get(src)
    if p == nil then
        return nil
    end
    if key == nil then
        return p.metadata
    end
    return p.metadata[key]
end

E.SetMetadata = guard(function(src, key, value)
    local p = ASX.get(src)
    if p == nil then
        return false, "no character loaded"
    end
    if type(key) ~= "string" or not key:match("^[%w_]+$") or #key > 32 then
        return false, "invalid key"
    end
    local previous = p.metadata[key]
    p.metadata[key] = value
    local ok, encoded = pcall(ASXJson.encode, p.metadata)
    if not ok or #encoded > 8192 then
        p.metadata[key] = previous
        return false, "metadata too large or not storable"
    end
    TriggerClientEvent("asx:setMetadata", p.source, key, value)
    return true
end)

-- Usable items ---------------------------------------------------------------------------------

local usable = {}

--- Marks an item usable; its uses go to the calling resource as asx:internal:useItem.
function E.RegisterUsableItem(item)
    if type(item) ~= "string" or not item:match("^[%w_%-]+$") or #item > 48 then
        return false
    end
    local owner = type(GetInvokingResource) == "function" and GetInvokingResource() or nil
    usable[item] = owner or GetCurrentResourceName()
    return true
end

function E.IsItemUsable(item)
    return usable[item] ~= nil
end

E.UseItem = guard(function(src, item, slotData)
    local p = ASX.get(src)
    local owner = usable[item]
    if p == nil or owner == nil then
        return false
    end
    TriggerEvent("asx:internal:useItem", owner, p.source, item, slotData)
    return true
end)

-- Characters (asx-multichar and asx-identity) --------------------------------------------------

E.ListCharacters = guard(ASXChars.list)
E.CreateCharacter = guard(ASXChars.create)
E.DeleteCharacter = guard(ASXChars.delete)
E.LoadCharacter = guard(ASXChars.load)
E.UnloadCharacter = guard(function(src, reason)
    local pid = ASX.pid(src)
    if pid == nil then
        return false, "invalid player"
    end
    return ASXChars.unload(pid, type(reason) == "string" and reason or "logout")
end)

E.SavePlayer = guard(function(src)
    return ASXChars.saveOne(ASX.pid(src))
end)
E.SavePlayers = guard(function()
    return true, ASXChars.saveAll()
end)

E.SetSkin = guard(function(src, skin)
    local p = ASX.get(src)
    local clean = ASXChars.cleanSkin(skin)
    if p == nil or clean == nil then
        return false, "invalid skin"
    end
    if not MySQL.transaction.await({ { query = "UPDATE asx_characters SET skin = ? WHERE citizenid = ?", values = { ASXJson.encode(clean), p.citizenid } } }) then
        return false, "could not save the skin"
    end
    if type(SetPlayerAppearance) == "function" then
        pcall(SetPlayerAppearance, p.source, clean)
    end
    return true
end)

-- Exports return one value, so these hand back { ok, value, error } instead of `ok, value|err`.
-- For headless tests (calls that come from no resource): takes a lock and never releases it,
-- as a call the engine stops part-way would.
function E.AsxTestLeakLock(key)
    local invoker = type(GetInvokingResource) == "function" and GetInvokingResource() or nil
    if invoker ~= nil or type(key) ~= "string" then
        return false
    end
    return ASX.tryLock(key)
end

-- imports.lua turns that back into two return values.
ASXResultExports = {
    AddMoney = true, RemoveMoney = true, ChangeMoneyWith = true, MoveMoney = true, SocietyDeposit = true, SocietyWithdraw = true, AddSocietyMoney = true, RemoveSocietyMoney = true, SetMoney = true, TransferMoney = true, SetJob = true, SetJobByCitizenId = true,
    SetDuty = true, SetMetadata = true, CreateCharacter = true, DeleteCharacter = true,
    LoadCharacter = true, UnloadCharacter = true, SetSkin = true,
}

for name, fn in pairs(ASXExports) do
    if ASXResultExports[name] then
        exports(name, function(...)
            local ok, v = fn(...)
            if ok == true then
                return { ok = true, value = v }
            end
            return { ok = false, error = tostring(v or "failed") }
        end)
    else
        exports(name, fn)
    end
end
