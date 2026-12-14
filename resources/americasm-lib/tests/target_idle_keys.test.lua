-- T-010 regression test: skip idle target key checks (`IsControlJustPressed` for E / Alt)
-- when far from every target zone and the target eye is closed, while keeping full
-- proximity interaction and target-eye behavior near a zone.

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

local function createClientEnv()
    local tickHandlers = {}
    local nuiMessages = {}
    local focusHistory = {}
    local keyChecks = {}
    local totalKeyChecks = 0
    local pressedKeys = {}
    local playerPos = { 0.0, 0.0, 0.0 }

    local env = setmetatable({
        GetCurrentResourceName = function()
            return "americasm-lib"
        end,
        OnTick = function(fn)
            tickHandlers[#tickHandlers + 1] = fn
        end,
        GetPlayerCoords = function()
            return playerPos[1], playerPos[2], playerPos[3]
        end,
        IsControlJustPressed = function(key)
            totalKeyChecks = totalKeyChecks + 1
            keyChecks[key] = (keyChecks[key] or 0) + 1
            return pressedKeys[key] == true
        end,
        SendNUIMessage = function(msg)
            nuiMessages[#nuiMessages + 1] = msg
        end,
        SetNuiFocus = function(focus, cursor)
            focusHistory[#focusHistory + 1] = { focus = focus, cursor = cursor }
        end,
        SetNuiFocusKeepInput = function() end,
        TriggerEvent = function() end,
        AddEventHandler = function() end,
        RegisterCommand = function() end,
        RegisterKeyMapping = function() end,
    }, { __index = _G })

    local chunk, err = load(initSource, "@" .. initPath, "t", env)
    Test.assert(chunk ~= nil, "failed to load init.lua: " .. tostring(err))
    local libObj = chunk()
    Test.assert(type(libObj) == "table" and type(libObj.target) == "table", "init.lua must return lib.target")

    local harness = {
        lib = libObj,
        nuiMessages = nuiMessages,
        focusHistory = focusHistory,
        setPos = function(x, y, z)
            playerPos[1], playerPos[2], playerPos[3] = x, y, z
        end,
        setPressed = function(keys)
            pressedKeys = keys or {}
        end,
        resetKeyChecks = function()
            totalKeyChecks = 0
            keyChecks = {}
        end,
        getTotalKeyChecks = function()
            return totalKeyChecks
        end,
        getKeyCheckCount = function(key)
            return keyChecks[key] or 0
        end,
        tick = function(dtMs)
            for i = 1, #tickHandlers do
                tickHandlers[i](dtMs)
            end
        end,
    }
    return harness
end

local h = createClientEnv()
local selectedCount = 0
local lastSelectedArgs = nil

local z1 = h.lib.target.addSphereZone({
    coords = { x = 100.0, y = 0.0, z = 0.0 },
    radius = 2.0,
    distance = 3.0,
    label = "Shop Counter",
    options = {
        {
            name = "browse_shop",
            label = "Browse Shop",
            args = "shop_1",
            onSelect = function(ctx)
                selectedCount = selectedCount + 1
                lastSelectedArgs = ctx.args
            end,
        },
    },
})

h.lib.target.addSphereZone({
    coords = { x = 250.0, y = 75.0, z = 10.0 },
    radius = 2.0,
    distance = 3.0,
    label = "Bank Teller",
    options = {
        { name = "open_bank", label = "Open Bank", onSelect = function() end },
    },
})

-- 1. Far from every target zone (eye closed): zero IsControlJustPressed calls during idle ticks.
h.setPos(0.0, 0.0, 0.0)
h.tick(50) -- settle proximity state
h.resetKeyChecks()

for _ = 1, 20 do
    h.tick(16)
end
for _ = 1, 20 do
    h.tick(50)
end
Test.assertEq(
    h.getTotalKeyChecks(),
    0,
    "idle ticks far from every target zone must not call IsControlJustPressed (E="
        .. tostring(h.getKeyCheckCount("E"))
        .. ", Alt="
        .. tostring(h.getKeyCheckCount("Alt"))
        .. ")"
)

-- Even if keys would report pressed while far away, idle path skips key checks and does not trigger.
h.setPressed({ E = true, Alt = true })
for _ = 1, 10 do
    h.tick(16)
end
h.tick(50)
h.setPressed({})
Test.assertEq(h.getTotalKeyChecks(), 0, "far-away ticks must still skip IsControlJustPressed")
Test.assertEq(selectedCount, 0, "far-away key state must not invoke target options")
Test.assertEq(#h.nuiMessages, 0, "far-away key state must not open target UI")

-- 2. Direct lib.target.step() far from every zone with eye closed also skips key checks.
h.resetKeyChecks()
local farZone = h.lib.target.step(0.0, 0.0, 0.0)
Test.assert(farZone == nil, "far step must return nil zone")
Test.assertEq(h.getTotalKeyChecks(), 0, "lib.target.step far from zones with eye closed must skip key checks")

-- 3. Moving near a zone: Alt opens the target eye, NUI select invokes onSelect, Alt closes the eye.
h.setPos(100.0, 0.5, 0.0)
h.tick(50) -- discover nearby zone (sets targetNearAny)
h.resetKeyChecks()

h.setPressed({ Alt = true })
h.tick(16) -- must respond immediately without waiting for idle poll interval
h.setPressed({})

Test.assert(h.getKeyCheckCount("Alt") >= 1, "Alt must be checked when near a target zone")
Test.assertEq(#h.nuiMessages, 1, "Alt near a zone must send targetShow")
Test.assertEq(h.nuiMessages[1].action, "targetShow", "expected targetShow NUI action")
Test.assertEq(h.nuiMessages[1].data.zoneId, z1, "targetShow must report active zoneId")
Test.assertEq(h.nuiMessages[1].data.title, "Shop Counter", "targetShow must report zone label")
Test.assertEq(#h.nuiMessages[1].data.options, 1, "targetShow must list available options")

h.lib.target._handleNuiSelect({ zoneId = z1, index = 1 })
Test.assertEq(selectedCount, 1, "selecting target option must invoke onSelect")
Test.assertEq(lastSelectedArgs, "shop_1", "selecting target option must pass args")
Test.assertEq(h.nuiMessages[#h.nuiMessages].action, "targetHide", "selecting option must hide target UI")

-- Re-open eye near zone, then toggle closed with Alt.
h.setPressed({ Alt = true })
h.tick(16)
Test.assertEq(h.nuiMessages[#h.nuiMessages].action, "targetShow", "second Alt near zone must reopen eye")
h.tick(16)
h.setPressed({})
Test.assertEq(h.nuiMessages[#h.nuiMessages].action, "targetHide", "Alt while eye is open must close eye")

-- 4. Quick-interact with E near a zone when eye is closed still invokes the first option.
h.setPressed({ E = true })
h.tick(16)
h.setPressed({})
Test.assertEq(selectedCount, 2, "E near a zone with eye closed must invoke first option")

-- 5. Walking far away while target eye is open auto-closes UI and resumes skipping key checks.
h.setPressed({ Alt = true })
h.tick(16)
h.setPressed({})
Test.assertEq(h.nuiMessages[#h.nuiMessages].action, "targetShow", "eye must open before walk-away check")

h.setPos(0.0, 0.0, 0.0)
h.tick(16)
Test.assertEq(h.nuiMessages[#h.nuiMessages].action, "targetHide", "leaving zone with eye open must auto-close UI")

h.resetKeyChecks()
for _ = 1, 20 do
    h.tick(16)
end
for _ = 1, 10 do
    h.tick(50)
end
Test.assertEq(h.getTotalKeyChecks(), 0, "after leaving zone and closing eye, idle ticks must skip key checks again")
