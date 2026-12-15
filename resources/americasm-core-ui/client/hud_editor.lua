-- AmericasM F04 Customizable HUD Editor & Resource Widget Registration API.
-- Allows any client Lua resource to register movable, resizable, safe-area-clamped HUD widgets
-- with anchor, min/max size, collapse policy, and live NUI editor preview without reconnecting.

local hudEditorOpen = false
local registeredResourceWidgets = {}

local function normalizePolicy(raw)
    local p = tostring(raw or "never"):lower()
    if p == "collapse-on-pause" or p == "collapse-on-creator" or p == "collapse-on-low-space" or p == "auto-hide-when-idle" then
        return p
    end
    return "never"
end

local function normalizeAnchor(raw)
    local a = tostring(raw or "top-left"):lower()
    local allowed = {
        ["top-left"] = true,
        ["top-center"] = true,
        ["top-right"] = true,
        ["middle-left"] = true,
        ["center"] = true,
        ["middle-right"] = true,
        ["bottom-left"] = true,
        ["bottom-center"] = true,
        ["bottom-right"] = true,
    }
    if allowed[a] then
        return a
    end
    return "top-left"
end

--- Registers a movable HUD widget owned by a client resource.
--- @param spec table { id, resource?, label, anchor?, offsetX?, offsetY?, width?, height?, minWidth?, minHeight?, maxWidth?, maxHeight?, resizable?, allowHide?, collapsePolicy?, priority? }
function RegisterHudWidget(spec)
    if type(spec) ~= "table" or type(spec.id) ~= "string" or spec.id == "" then
        return false, "widget spec requires non-empty string id"
    end
    local resName = tostring(spec.resource or (type(GetCurrentResourceName) == "function" and GetCurrentResourceName()) or "resource")
    local entry = {
        id = spec.id:lower(),
        resource = resName,
        label = tostring(spec.label or spec.id),
        anchor = normalizeAnchor(spec.anchor),
        offsetX = math.floor(tonumber(spec.offsetX) or 0),
        offsetY = math.floor(tonumber(spec.offsetY) or 0),
        width = math.max(48, math.floor(tonumber(spec.width) or 220)),
        height = math.max(20, math.floor(tonumber(spec.height) or 56)),
        minWidth = math.max(48, math.floor(tonumber(spec.minWidth) or 140)),
        minHeight = math.max(20, math.floor(tonumber(spec.minHeight) or 32)),
        maxWidth = math.max(120, math.floor(tonumber(spec.maxWidth) or 640)),
        maxHeight = math.max(40, math.floor(tonumber(spec.maxHeight) or 360)),
        resizable = spec.resizable ~= false,
        allowHide = spec.allowHide ~= false,
        collapsePolicy = normalizePolicy(spec.collapsePolicy),
        priority = math.max(0, math.min(255, math.floor(tonumber(spec.priority) or 50))),
    }
    registeredResourceWidgets[entry.id] = entry
    TriggerEvent("americasm:hud:widgetRegistered", entry)
    return true
end

--- Unregisters a previously registered resource HUD widget by id.
function UnregisterHudWidget(widgetId)
    if type(widgetId) ~= "string" or widgetId == "" then
        return false
    end
    local key = widgetId:lower()
    if registeredResourceWidgets[key] == nil then
        return false
    end
    registeredResourceWidgets[key] = nil
    TriggerEvent("americasm:hud:widgetUnregistered", key)
    return true
end

--- Opens the native in-game HUD Layout Editor with live preview (never traps NUI focus on index.html).
function OpenHudEditor()
    hudEditorOpen = true
    if type(TriggerEvent) == "function" then
        pcall(TriggerEvent, "americasm:hud:internal", "open", {})
        pcall(TriggerEvent, "americasm:hud:editorStateChanged", true)
    end
end

--- Closes the native in-game HUD Layout Editor cleanly.
function CloseHudEditor()
    hudEditorOpen = false
    if type(TriggerEvent) == "function" then
        pcall(TriggerEvent, "americasm:hud:internal", "close", {})
        pcall(TriggerEvent, "americasm:hud:editorStateChanged", false)
    end
end

function ToggleHudEditor()
    hudEditorOpen = not hudEditorOpen
    if type(TriggerEvent) == "function" then
        pcall(TriggerEvent, "americasm:hud:internal", "toggle", {})
        pcall(TriggerEvent, "americasm:hud:editorStateChanged", hudEditorOpen)
    end
end

function GetRegisteredHudWidgets()
    return registeredResourceWidgets
end

-- Core `keybinds.rs` owns the authoritative `hud_editor` (F12) keybind;
-- do not register a duplicate `RegisterKeyMapping` here.

if type(RegisterCommand) == "function" then
    RegisterCommand("hudedit", function()
        ToggleHudEditor()
    end, false)
end

local function forwardHudAction(actionName)
    if type(RegisterNUICallback) ~= "function" then
        return
    end
    RegisterNUICallback(actionName, function(data, cb)
        TriggerEvent("americasm:hud:action", actionName, data or {})
        if type(cb) == "function" then
            cb({ ok = true })
        end
    end)
end

forwardHudAction("hud:updateWidget")
forwardHudAction("hud:resetWidget")
forwardHudAction("hud:resetAll")
forwardHudAction("hud:selectProfile")
forwardHudAction("hud:createProfile")
forwardHudAction("hud:deleteProfile")
forwardHudAction("hud:bindServer")
forwardHudAction("hud:setGrid")
forwardHudAction("hud:setSafeArea")
forwardHudAction("hud:save")

if type(RegisterNUICallback) == "function" then
    RegisterNUICallback("hud:close", function(_data, cb)
        CloseHudEditor()
        if type(cb) == "function" then
            cb({ ok = true })
        end
    end)
end

if type(AddEventHandler) == "function" then
    AddEventHandler("onResourceStop", function(resName)
        if resName == "americasm-core-ui" and hudEditorOpen then
            CloseHudEditor()
        end
    end)
end

if type(exports) == "function" or type(exports) == "table" then
    exports("RegisterHudWidget", RegisterHudWidget)
    exports("UnregisterHudWidget", UnregisterHudWidget)
    exports("OpenHudEditor", OpenHudEditor)
    exports("CloseHudEditor", CloseHudEditor)
    exports("ToggleHudEditor", ToggleHudEditor)
    exports("IsHudEditorOpen", function() return hudEditorOpen end)
    exports("GetRegisteredHudWidgets", GetRegisteredHudWidgets)
end
