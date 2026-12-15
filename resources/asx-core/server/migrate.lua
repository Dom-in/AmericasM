-- Applies ASX_SCHEMA in order. Each migration and its asx_migrations row commit together, so a
-- failed migration leaves no half-built tables behind and is retried on the next start.

local state = { status = "pending", version = 0, error = nil }
local readyHandlers = {}

local function log(msg)
    print("[asx-core] " .. msg)
end

local function appliedVersions()
    local rows = MySQL.query.await("SELECT version FROM asx_migrations")
    local seen = {}
    for i = 1, #(rows or {}) do
        seen[tonumber(rows[i].version)] = true
    end
    return seen
end

local function run()
    MySQL.query.await([[CREATE TABLE IF NOT EXISTS asx_migrations (
        version INT NOT NULL,
        name VARCHAR(96) NOT NULL,
        applied_at INT NOT NULL,
        PRIMARY KEY (version)
    )]])
    local seen = appliedVersions()
    for i = 1, #ASX_SCHEMA do
        local m = ASX_SCHEMA[i]
        if m.version ~= i then
            error(("migration #%d declares version %s; versions must be 1..n with no gaps"):format(i, tostring(m.version)), 0)
        end
        if not seen[m.version] then
            local steps = {}
            for s = 1, #m.statements do
                steps[s] = { query = m.statements[s] }
            end
            steps[#steps + 1] = {
                query = "INSERT INTO asx_migrations (version, name, applied_at) VALUES (?, ?, ?)",
                values = { m.version, m.name, os.time() },
            }
            if not MySQL.transaction.await(steps) then
                error(("migration %d (%s) failed and was rolled back"):format(m.version, m.name), 0)
            end
            log(("schema migration %d applied: %s"):format(m.version, m.name))
        end
        state.version = m.version
    end
end

function ASXMigrate()
    if state.status == "running" then
        return false
    end
    state.status, state.error = "running", nil
    CreateThread(function()
        local ok, err = MySQLProtectedRun(run)
        if ok then
            state.status = "ready"
            log(("schema ready at version %d"):format(state.version))
            local handlers = readyHandlers
            readyHandlers = {}
            for i = 1, #handlers do
                local okH, errH = pcall(handlers[i])
                if not okH then
                    log("schema ready handler failed: " .. tostring(errH))
                end
            end
        else
            state.status, state.error = "failed", tostring(err)
            log("schema FAILED: " .. state.error)
        end
    end)
    return true
end

--- Runs fn once the schema is ready (right away if it already is).
function ASXOnSchemaReady(fn)
    if state.status == "ready" then
        fn()
    else
        readyHandlers[#readyHandlers + 1] = fn
    end
end

function ASXSchemaState()
    return { status = state.status, version = state.version, latest = #ASX_SCHEMA, error = state.error }
end
