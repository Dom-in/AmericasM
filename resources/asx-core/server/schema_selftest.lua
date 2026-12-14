-- Schema self-test: proves the database itself refuses what ASX must never store, so a bug in
-- Lua can at worst fail a transaction, never corrupt balances or ownership. Runs on a scratch
-- user whose rows are removed afterwards. Console: `asx_schematest`.

local result = nil
local running = false
local SCRATCH_USER = "asx:selftest"

local function runChecks()
    local checks, failures = 0, {}
    local function check(cond, label)
        checks = checks + 1
        if not cond then
            failures[#failures + 1] = label
        end
    end
    local now = os.time()
    MySQL.query.await("DELETE FROM asx_users WHERE identifier = ?", { SCRATCH_USER })

    check(MySQL.transaction.await({
        { query = "INSERT INTO asx_users (identifier, display_name, created_at, last_seen) VALUES (?, ?, ?, ?)", values = { SCRATCH_USER, "selftest", now, now } },
        { query = "INSERT INTO asx_characters (citizenid, identifier, slot, firstname, lastname, dob, sex, height, cash, bank, metadata, created_at, last_played) VALUES (?, ?, 1, 'Test', 'Subject', '1990-01-01', 'x', 180, 100, 500, '{}', ?, ?)", values = { "ZZSELF01", SCRATCH_USER, now, now } },
        { query = "INSERT INTO asx_stashes (inv_id, kind, label, owner, max_slots, max_weight, created_at) VALUES (?, 'player', 'Pockets', ?, 40, 30000, ?)", values = { "player:ZZSELF01", "ZZSELF01", now } },
        { query = "INSERT INTO asx_inventory (inv_id, slot, item, count) VALUES (?, 1, 'water', 3)", values = { "player:ZZSELF01" } },
    }), "seed a user, character, pocket and item")

    check(MySQL.transaction.await({
        { query = "UPDATE asx_characters SET bank = bank + 50 WHERE citizenid = ?", values = { "ZZSELF01" } },
        { query = "UPDATE asx_characters SET cash = cash - 101 WHERE citizenid = ?", values = { "ZZSELF01" } },
    }) == false, "an overdraft fails the whole transaction")
    local row = MySQL.single.await("SELECT cash, bank FROM asx_characters WHERE citizenid = ?", { "ZZSELF01" })
    check(row ~= nil and row.cash == 100 and row.bank == 500, "the credit before the overdraft rolled back")

    check(MySQL.transaction.await({
        { query = "UPDATE asx_characters SET slot = 1 WHERE citizenid = ?", values = { "ZZSELF01" } },
        { query = "INSERT INTO asx_characters (citizenid, identifier, slot, firstname, lastname, dob, sex, height, metadata, created_at, last_played) VALUES ('ZZSELF02', ?, 1, 'A', 'B', '1990-01-01', 'm', 180, '{}', ?, ?)", values = { SCRATCH_USER, now, now } },
    }) == false, "two characters cannot share a slot")
    check(MySQL.transaction.await({
        { query = "INSERT INTO asx_inventory (inv_id, slot, item, count) VALUES (?, 2, 'water', 0)", values = { "player:ZZSELF01" } },
    }) == false, "an empty stack cannot be stored")
    check(MySQL.transaction.await({
        { query = "INSERT INTO asx_inventory (inv_id, slot, item, count) VALUES ('nowhere', 1, 'water', 1)" },
    }) == false, "items cannot live in a container that does not exist")
    check(MySQL.transaction.await({
        { query = "INSERT INTO asx_vehicles (plate, citizenid, model, garage, state, state_changed_at, created_at) VALUES ('ZZSELF', ?, 'sedan', 'legion', 'flying', ?, ?)", values = { "ZZSELF01", now, now } },
    }) == false, "vehicle state must be stored, out or impound")
    check(MySQL.transaction.await({
        { query = "INSERT INTO asx_vehicles (plate, citizenid, model, garage, engine_health, state_changed_at, created_at) VALUES ('ZZSELF', ?, 'sedan', 'legion', 1.5, ?, ?)", values = { "ZZSELF01", now, now } },
    }) == false, "vehicle health stays within 0..1")
    check(MySQL.transaction.await({
        { query = "INSERT INTO asx_vehicles (plate, citizenid, model, garage, state_changed_at, created_at) VALUES ('ZZSELF', ?, 'sedan', 'legion', ?, ?)", values = { "ZZSELF01", now, now } },
        { query = "INSERT INTO asx_invoices (recipient, label, amount, created_at, due_at) VALUES (?, 'Selftest', 25, ?, ?)", values = { "ZZSELF01", now, now } },
    }), "a valid vehicle and invoice are accepted")

    MySQL.query.await("DELETE FROM asx_characters WHERE citizenid = ?", { "ZZSELF01" })
    local leftovers = (MySQL.scalar.await("SELECT COUNT(*) FROM asx_inventory WHERE inv_id = ?", { "player:ZZSELF01" }) or 0)
        + (MySQL.scalar.await("SELECT COUNT(*) FROM asx_stashes WHERE owner = ?", { "ZZSELF01" }) or 0)
        + (MySQL.scalar.await("SELECT COUNT(*) FROM asx_vehicles WHERE citizenid = ?", { "ZZSELF01" }) or 0)
        + (MySQL.scalar.await("SELECT COUNT(*) FROM asx_invoices WHERE recipient = ?", { "ZZSELF01" }) or 0)
    check(leftovers == 0, "deleting a character removes everything it owned")

    MySQL.query.await("DELETE FROM asx_users WHERE identifier = ?", { SCRATCH_USER })
    return { ok = #failures == 0, checks = checks, failures = failures }
end

local function start()
    if running then
        return false
    end
    running, result = true, nil
    CreateThread(function()
        local ok, res = MySQLProtectedRun(runChecks)
        if not ok then
            res = { ok = false, checks = 0, failures = { tostring(res) } }
        end
        result, running = res, false
        print(("[asx-core] schema self-test %s (%d checks)%s"):format(
            res.ok and "passed" or "FAILED", res.checks,
            res.ok and "" or (": " .. table.concat(res.failures, "; "))))
    end)
    return true
end

exports("SchemaSelfTest", function()
    local started = false
    ASXOnSchemaReady(function()
        started = start()
    end)
    return started
end)
exports("SchemaSelfTestResult", function()
    return result
end)

RegisterCommand("asx_schematest", function(src)
    if src == 0 then
        ASXOnSchemaReady(start)
    end
end, true)
