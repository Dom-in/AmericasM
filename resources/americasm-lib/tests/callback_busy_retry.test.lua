-- T-015 regression test: lib.callback single jittered retry (250-400 ms) on `busy`,
-- succeeding when retry succeeds and returning `nil, "server busy"` if retry also gets `busy`.

local function resolveInitPath()
    local candidates = {}
    local _, err = pcall(error, "locate")
    if type(err) == "string" then
        local src = err:match("^(.-):%d+:")
        if type(src) == "string" and src ~= "" then
            local dir = src:gsub("[/\\][^/\\]+$", "")
            local parent = dir:gsub("[/\\][^/\\]+$", "")
            if parent ~= "" and parent ~= dir then
                candidates[#candidates + 1] = parent .. "/init.lua"
            end
        end
    end
    candidates[#candidates + 1] = "resources/americasm-lib/init.lua"
    candidates[#candidates + 1] = "init.lua"
    -- cargo runs the harness from tools/americasm-cli; the chunk name above is truncated there.
    candidates[#candidates + 1] = "../../resources/americasm-lib/init.lua"
    for i = 1, #candidates do
        local f = io.open(candidates[i], "rb")
        if f then
            local src = f:read("*a")
            f:close()
            return src, candidates[i]
        end
    end
    error("could not locate resources/americasm-lib/init.lua")
end

local initSource, initPath = resolveInitPath()

local function createCallbackEnv(opts)
    opts = opts or {}
    local awaitCalls = {}
    local triggerCalls = {}
    local waits = {}
    local timeouts = {}
    local awaitQueue = opts.awaitQueue or {}
    local triggerQueue = opts.triggerQueue or {}

    local env = setmetatable({
        GetCurrentResourceName = function()
            return "americasm-lib"
        end,
        OnTick = function() end,
        Wait = function(ms)
            waits[#waits + 1] = ms
        end,
        SetTimeout = function(ms, fn)
            timeouts[#timeouts + 1] = { ms = ms, fn = fn }
        end,
        AwaitServerCallback = function(name, timeoutMs, ...)
            local idx = #awaitCalls + 1
            awaitCalls[idx] = {
                name = name,
                timeoutMs = timeoutMs,
                args = table.pack(...),
            }
            local resp = awaitQueue[idx]
            if type(resp) == "function" then
                return resp(name, timeoutMs, ...)
            elseif type(resp) == "table" then
                return resp[1], resp[2]
            end
            return false, "no mock response"
        end,
        TriggerServerCallback = function(name, cb, ...)
            local idx = #triggerCalls + 1
            triggerCalls[idx] = {
                name = name,
                cb = cb,
                args = table.pack(...),
            }
            local resp = triggerQueue[idx]
            if type(resp) == "table" and type(cb) == "function" then
                cb(resp[1], resp[2])
            end
            return idx
        end,
        TriggerEvent = function() end,
        AddEventHandler = function() end,
        RegisterCommand = function() end,
        RegisterKeyMapping = function() end,
    }, { __index = _G })

    local chunk, err = load(initSource, "@" .. initPath, "t", env)
    Test.assert(chunk ~= nil, "failed to load init.lua: " .. tostring(err))
    local libObj = chunk()
    Test.assert(type(libObj) == "table" and type(libObj.callback) == "table", "init.lua must return lib.callback")

    return {
        lib = libObj,
        awaitCalls = awaitCalls,
        triggerCalls = triggerCalls,
        waits = waits,
        timeouts = timeouts,
        flushTimeouts = function()
            local ran = 0
            while #timeouts > 0 do
                local nextTimer = table.remove(timeouts, 1)
                ran = ran + 1
                nextTimer.fn()
            end
            return ran
        end,
    }
end

-- 1. First attempt returns `busy`, single jittered retry (250-400 ms) succeeds with exact args.
do
    local h = createCallbackEnv({
        awaitQueue = {
            { false, "busy" },
            { true, { balance = 750 } },
        },
    })
    local res, ok = h.lib.callback.await("bank:balance", "checking", 42)
    Test.assert(type(res) == "table" and res.balance == 750, "retry success must return server payload")
    Test.assertEq(ok, true, "retry success must return true as second value")
    Test.assertEq(#h.awaitCalls, 2, "must call AwaitServerCallback exactly twice on busy -> ok")
    Test.assertEq(#h.waits, 1, "must Wait exactly once before retrying")
    Test.assert(
        type(h.waits[1]) == "number" and h.waits[1] >= 250 and h.waits[1] <= 400,
        "retry delay must be within 250-400 ms, got " .. tostring(h.waits[1])
    )
    Test.assertEq(h.awaitCalls[1].name, "bank:balance")
    Test.assertEq(h.awaitCalls[2].name, "bank:balance")
    Test.assertEq(h.awaitCalls[1].timeoutMs, 10000)
    Test.assertEq(h.awaitCalls[2].timeoutMs, 10000)
    Test.assertEq(h.awaitCalls[2].args.n, 2)
    Test.assertEq(h.awaitCalls[2].args[1], "checking")
    Test.assertEq(h.awaitCalls[2].args[2], 42)
end

-- 2. First attempt AND retry both return `busy` -> returns `nil, "server busy"` after exactly 1 retry.
do
    local h = createCallbackEnv({
        awaitQueue = {
            { false, "busy" },
            { false, "busy" },
            { true, { should_never_run = true } },
        },
    })
    local res, err = h.lib.callback.await("inventory:open", "stash_1")
    Test.assertEq(res, nil, "double busy must return nil")
    Test.assertEq(err, "server busy", "double busy must return 'server busy' error string")
    Test.assertEq(#h.awaitCalls, 2, "must retry at most ONCE (total 2 calls)")
    Test.assertEq(#h.waits, 1, "must Wait exactly once")
    Test.assert(
        h.waits[1] >= 250 and h.waits[1] <= 400,
        "retry delay must be within 250-400 ms, got " .. tostring(h.waits[1])
    )
end

-- 3. Jitter check: delays across repeated busy retries span multiple values within [250, 400].
do
    local seen = {}
    local distinct = 0
    for _ = 1, 24 do
        local h = createCallbackEnv({
            awaitQueue = {
                { false, "busy" },
                { true, "ok" },
            },
        })
        local res, ok = h.lib.callback.await("hud:ping")
        Test.assertEq(res, "ok")
        Test.assertEq(ok, true)
        Test.assertEq(#h.waits, 1)
        local d = h.waits[1]
        Test.assert(d >= 250 and d <= 400 and math.floor(d) == d, "delay must be integer in [250, 400], got " .. tostring(d))
        if not seen[d] then
            seen[d] = true
            distinct = distinct + 1
        end
    end
    Test.assert(distinct >= 2, "retry delay must be jittered (got only " .. tostring(distinct) .. " distinct value)")
end

-- 4. Non-busy errors and `ok = true, res = "busy"` must NOT trigger any retry.
do
    local h1 = createCallbackEnv({ awaitQueue = { { false, "timeout" } } })
    local r1, e1 = h1.lib.callback.await("shop:list")
    Test.assertEq(r1, nil)
    Test.assertEq(e1, "timeout")
    Test.assertEq(#h1.awaitCalls, 1)
    Test.assertEq(#h1.waits, 0)

    local h2 = createCallbackEnv({ awaitQueue = { { true, "busy" } } })
    local r2, e2 = h2.lib.callback.await("npc:status")
    Test.assertEq(r2, "busy")
    Test.assertEq(e2, true)
    Test.assertEq(#h2.awaitCalls, 1)
    Test.assertEq(#h2.waits, 0)
end

-- 5. awaitWithTimeout preserves custom timeout and nil holes in varargs across retry.
do
    local h = createCallbackEnv({
        awaitQueue = {
            { false, "busy" },
            { true, "bought" },
        },
    })
    local res, ok = h.lib.callback.awaitWithTimeout("shop:buy", 3500, "water", nil, 2)
    Test.assertEq(res, "bought")
    Test.assertEq(ok, true)
    Test.assertEq(#h.awaitCalls, 2)
    Test.assertEq(h.awaitCalls[1].timeoutMs, 3500)
    Test.assertEq(h.awaitCalls[2].timeoutMs, 3500)
    Test.assertEq(h.awaitCalls[2].args.n, 3)
    Test.assertEq(h.awaitCalls[2].args[1], "water")
    Test.assertEq(h.awaitCalls[2].args[2], nil)
    Test.assertEq(h.awaitCalls[2].args[3], 2)
end

-- 6. lib.callback.trigger also retries once via SetTimeout(250..400) on `busy`.
do
    local gotOk, gotRes = nil, nil
    local h = createCallbackEnv({
        triggerQueue = {
            { false, "busy" },
            { true, { job = "ems" } },
        },
    })
    h.lib.callback.trigger("jobs:select", function(ok, res)
        gotOk, gotRes = ok, res
    end, "ems")
    Test.assertEq(#h.triggerCalls, 1, "initial trigger call issued")
    Test.assertEq(gotOk, nil, "callback must not fire before busy retry")
    Test.assertEq(#h.timeouts, 1, "busy trigger must schedule one retry timer")
    local delay = h.timeouts[1].ms
    Test.assert(delay >= 250 and delay <= 400, "trigger retry delay must be in [250, 400], got " .. tostring(delay))
    h.flushTimeouts()
    Test.assertEq(#h.triggerCalls, 2, "retry trigger call issued once")
    Test.assertEq(gotOk, true)
    Test.assert(type(gotRes) == "table" and gotRes.job == "ems")

    -- Double busy on trigger delivers (false, "server busy") with no second retry.
    local bOk, bRes = nil, nil
    local hBusy = createCallbackEnv({
        triggerQueue = {
            { false, "busy" },
            { false, "busy" },
        },
    })
    hBusy.lib.callback.trigger("jobs:select", function(ok, res)
        bOk, bRes = ok, res
    end, "ems")
    Test.assertEq(#hBusy.timeouts, 1)
    hBusy.flushTimeouts()
    Test.assertEq(#hBusy.triggerCalls, 2)
    Test.assertEq(#hBusy.timeouts, 0, "must not schedule a second retry")
    Test.assertEq(bOk, false)
    Test.assertEq(bRes, "server busy")
end
