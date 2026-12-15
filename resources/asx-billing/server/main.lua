-- Bills. The recipient pays or declines; paying moves the money and marks the bill paid in the
-- same transaction, so a bill can never be paid twice.

local C = ASXBillingConfig
local paying = {} -- bill id -> true while a payment for it is running

local function trusted()
    local invoker = type(GetInvokingResource) == "function" and GetInvokingResource() or nil
    if invoker == nil or invoker == GetCurrentResourceName() or invoker:sub(1, 4) == "asx-" then
        return true
    end
    for _, name in ipairs(ASXConfig.trustedResources or {}) do
        if name == invoker then
            return true
        end
    end
    return false
end

local function friendly(err)
    if err == "insufficient funds" then
        return "not enough money"
    end
    return err or "failed"
end

local function db(fn, ...)
    local ok, a, b = pcall(fn, ...)
    if not ok then
        local msg = tostring(a)
        if msg:find("CreateThread", 1, true) or msg:find("DB calls per tick", 1, true) then
            return nil, "busy"
        end
        print(("[asx-billing] database error: %s"):format(msg))
        return nil, "failed"
    end
    return a, b
end

local function close(a, b)
    local ax, ay, az = GetPlayerCoords(a)
    local bx, by, bz = GetPlayerCoords(b)
    if not (tonumber(ax) and tonumber(bx)) then
        return false
    end
    local dx, dy, dz = ax - bx, ay - by, az - bz
    return dx * dx + dy * dy + dz * dz <= C.reach * C.reach
end

local function cleanLabel(label)
    if type(label) ~= "string" then
        return nil
    end
    label = label:gsub("[%c]", ""):gsub("^%s+", ""):gsub("%s+$", "")
    if #label < 2 then
        return nil
    end
    return label:sub(1, 96)
end

--- Sends a bill. Returns ok, bill id or error.
local function send(src, target, amount, label, company)
    local from, to = ASX.GetPlayerFromId(tonumber(src) or -1), ASX.GetPlayerFromId(tonumber(target) or -1)
    if from == nil then
        return false, "no character loaded"
    end
    if to == nil then
        return false, "that person is not here"
    end
    if to.citizenid == from.citizenid then
        return false, "you cannot bill yourself"
    end
    local n = math.tointeger(tonumber(amount))
    if n == nil or n < 1 or n > C.maxAmount then
        return false, "enter an amount between $1 and $" .. C.maxAmount
    end
    label = cleanLabel(label)
    if label == nil then
        return false, "add a reason"
    end
    if not close(from.source, to.source) then
        return false, "you need to be next to them"
    end
    local society = nil
    if company then
        local job = from.getJob()
        if type(job) ~= "table" or not C.companyJobs[job.name] then
            return false, "your job cannot send bills"
        end
        if not job.onduty then
            return false, "go on duty first"
        end
        society = job.name
    end
    local now = os.time()
    local id, err = db(MySQL.insert.await,
        "INSERT INTO asx_invoices (recipient, sender, society, label, amount, status, created_at, due_at) VALUES (?, ?, NULLIF(?, ''), ?, ?, 'unpaid', ?, ?)",
        { to.citizenid, from.citizenid, society or "", label, n, now, now + C.dueDays * 86400 })
    if not id then
        return false, err or "failed"
    end
    local fromLabel = society and from.getJob().label or from.getName()
    TriggerClientEvent("asx:billing:received", to.source, { id = id, label = label, amount = n, from = fromLabel })
    return true, id
end

local function bills(citizenid)
    local keep = os.time() - C.keepPaidDays * 86400
    local rows = db(MySQL.query.await, [[
        SELECT i.id, i.recipient, i.sender, i.society, i.label, i.amount, i.status, i.created_at, i.due_at, i.settled_at,
               s.firstname AS s_first, s.lastname AS s_last, r.firstname AS r_first, r.lastname AS r_last
        FROM asx_invoices i
        LEFT JOIN asx_characters s ON s.citizenid = i.sender
        LEFT JOIN asx_characters r ON r.citizenid = i.recipient
        WHERE (i.recipient = ? OR i.sender = ?) AND (i.status = 'unpaid' OR i.created_at > ?)
        ORDER BY i.id DESC LIMIT ]] .. math.floor(C.listLimit), { citizenid, citizenid, keep })
    if rows == nil then
        return nil
    end
    local jobs = ASX.GetJobs and ASX.GetJobs() or {}
    local now, out = os.time(), { toPay = {}, sent = {} }
    for _, r in ipairs(rows) do
        local society = r.society ~= nil and r.society ~= "" and r.society or nil
        local bill = {
            id = r.id, label = r.label, amount = r.amount, status = r.status,
            at = r.created_at, due = r.due_at, settled = r.settled_at,
            overdue = r.status == "unpaid" and r.due_at < now,
            from = society and (jobs[society] and jobs[society].label or society) or (r.s_first and (r.s_first .. " " .. r.s_last) or "Unknown"),
            to = r.r_first and (r.r_first .. " " .. r.r_last) or "Unknown",
            company = society ~= nil,
        }
        if r.recipient == citizenid then
            out.toPay[#out.toPay + 1] = bill
        else
            out.sent[#out.sent + 1] = bill
        end
    end
    return out
end

local function pay(src, id, account)
    local xPlayer = ASX.GetPlayerFromId(src)
    id = math.tointeger(tonumber(id))
    if xPlayer == nil or id == nil then
        return false, "invalid bill"
    end
    if account ~= "cash" and account ~= "bank" then
        account = "bank"
    end
    if paying[id] then
        return false, "busy"
    end
    paying[id] = true
    local ok, res = pcall(function()
        local bill, err = db(MySQL.single.await, "SELECT recipient, sender, society, label, amount, status FROM asx_invoices WHERE id = ?", { id })
        if bill == nil then
            return { false, err == "busy" and "busy" or "bill not found" }
        end
        if bill.recipient ~= xPlayer.citizenid then
            return { false, "bill not found" }
        end
        if bill.status ~= "unpaid" then
            return { false, "this bill is already " .. bill.status }
        end
        local mark = { { query = "UPDATE asx_invoices SET status = 'paid', settled_at = ? WHERE id = ? AND status = 'unpaid'", values = { os.time(), id } } }
        local reason = ("Bill #%d · %s"):format(id, bill.label)
        if bill.society ~= nil and bill.society ~= "" then
            return { ASX.core("SocietyDeposit", src, bill.society, account, bill.amount, reason, mark) }
        elseif bill.sender ~= nil then
            return { ASX.core("TransferMoney", src, bill.sender, account, bill.amount, reason, mark) }
        end
        db(MySQL.update.await, "UPDATE asx_invoices SET status = 'cancelled', settled_at = ? WHERE id = ? AND status = 'unpaid'", { os.time(), id })
        return { false, "the sender no longer exists; the bill was cancelled" }
    end)
    paying[id] = nil
    if not ok then
        print(("[asx-billing] pay error: %s"):format(tostring(res)))
        return false, "failed"
    end
    if res[1] then
        local bill = db(MySQL.single.await, "SELECT sender FROM asx_invoices WHERE id = ?", { id })
        local sender = bill and bill.sender and ASX.GetPlayerFromCitizenId(bill.sender)
        if sender then
            TriggerClientEvent("asx:billing:paid", sender.source, { id = id })
        end
        return true
    end
    return false, friendly(res[2])
end

local function settle(src, id, status)
    local xPlayer = ASX.GetPlayerFromId(src)
    id = math.tointeger(tonumber(id))
    if xPlayer == nil or id == nil or paying[id] then
        return false, "invalid bill"
    end
    local who = status == "declined" and "recipient" or "sender"
    local n, err = db(MySQL.update.await,
        ("UPDATE asx_invoices SET status = ?, settled_at = ? WHERE id = ? AND %s = ? AND status = 'unpaid'"):format(who),
        { status, os.time(), id, xPlayer.citizenid })
    if n == nil then
        return false, err
    end
    return n > 0, n > 0 and nil or "this bill can no longer be changed"
end

-- Network ----------------------------------------------------------------------------------------

local function answer(src, ok, err)
    local xPlayer = ASX.GetPlayerFromId(src)
    local list = xPlayer and bills(xPlayer.citizenid)
    return { ok = ok == true, error = not ok and friendly(err) or nil, bills = list }
end

lib.callback.register("asx:billing:list", function(src)
    if not lib.throttle("asx:billing:list", src, 6, 2) then
        return { ok = false, error = "slow down" }
    end
    local xPlayer = ASX.GetPlayerFromId(src)
    if xPlayer == nil then
        return { ok = false, error = "no character loaded" }
    end
    local list = bills(xPlayer.citizenid)
    local job = xPlayer.getJob()
    return {
        ok = list ~= nil, error = list == nil and "busy" or nil, bills = list,
        canCompany = type(job) == "table" and C.companyJobs[job.name] == true,
        companyLabel = type(job) == "table" and job.label or nil,
    }
end)

lib.callback.register("asx:billing:send", function(src, target, amount, label, company)
    if not lib.throttle("asx:billing:send", src, 6, 1) then
        return { ok = false, error = "slow down" }
    end
    local ok, err = send(src, target, amount, label, company == true)
    return answer(src, ok, err)
end)

lib.callback.register("asx:billing:pay", function(src, id, account)
    if not lib.throttle("asx:billing:act", src, 8, 3) then
        return { ok = false, error = "slow down" }
    end
    return answer(src, pay(src, id, account))
end)

lib.callback.register("asx:billing:decline", function(src, id)
    if not lib.throttle("asx:billing:act", src, 8, 3) then
        return { ok = false, error = "slow down" }
    end
    return answer(src, settle(src, id, "declined"))
end)

lib.callback.register("asx:billing:cancel", function(src, id)
    if not lib.throttle("asx:billing:act", src, 8, 3) then
        return { ok = false, error = "slow down" }
    end
    return answer(src, settle(src, id, "cancelled"))
end)

exports("SendBill", function(src, target, amount, label, company)
    if not trusted() then
        return { ok = false, error = "caller not allowed" }
    end
    local ok, v = send(src, target, amount, label, company == true)
    return ok and { ok = true, value = v } or { ok = false, error = v }
end)

exports("GetBills", function(citizenid)
    return type(citizenid) == "string" and bills(citizenid) or nil
end)
