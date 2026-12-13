-- Universal Command Palette (F01) client Lua bridge for americasm-core-ui.
--
-- Registers the configurable palette keybind, command entry points, and clean
-- metadata registration / lifecycle hooks for third-party resources.

local registered_meta = {}
local resource_generations = {}

local function trim_str(val, max_len)
    if type(val) ~= "string" then
        return ""
    end
    local cleaned = val:gsub("[%c]", "")
    cleaned = cleaned:gsub("^%s+", "")
    cleaned = cleaned:gsub("%s+$", "")
    if #cleaned > max_len then
        return cleaned:sub(1, max_len)
    end
    return cleaned
end

local function normalize_command(name)
    local cleaned = trim_str(name, 64):gsub("^/+", ""):gsub("%s+", "")
    return cleaned:lower()
end

local function sanitize_list(list, max_items, max_item_len)
    local out = {}
    if type(list) ~= "table" then
        return out
    end
    for i = 1, math.min(#list, max_items) do
        local item = trim_str(list[i], max_item_len)
        if item ~= "" then
            out[#out + 1] = item
        end
    end
    return out
end

local function sanitize_args(args)
    local out = {}
    if type(args) ~= "table" then
        return out
    end
    for i = 1, math.min(#args, 12) do
        local a = args[i]
        if type(a) == "table" then
            local arg_name = trim_str(a.name, 32)
            if arg_name ~= "" then
                out[#out + 1] = {
                    name = arg_name,
                    kind = trim_str(a.kind or "text", 24):lower(),
                    required = a.required ~= false,
                    description = trim_str(a.description or "", 96),
                    default = a.default ~= nil and trim_str(tostring(a.default), 48) or nil,
                    values = sanitize_list(a.values, 12, 32),
                }
            end
        end
    end
    return out
end

--- Registers rich Command Palette metadata for an existing or newly registered command.
--- Resources call this alongside `RegisterCommand(name, fn, restricted)` to provide
--- descriptions, usage syntax, examples, aliases, and typed argument suggestions.
function RegisterCommandMetadata(command_name, meta)
    local cmd = normalize_command(command_name)
    if cmd == "" or type(meta) ~= "table" then
        return false
    end

    local resource = trim_str(
        meta.resource or (type(GetCurrentResourceName) == "function" and GetCurrentResourceName()) or "unknown",
        48
    ):lower()
    if resource == "" then
        resource = "unknown"
    end

    local gen = resource_generations[resource] or 1
    resource_generations[resource] = gen

    local entry = {
        resource = resource,
        command = cmd,
        generation = gen,
        category = trim_str(meta.category or "General", 32),
        description = trim_str(meta.description or "", 180),
        usage = trim_str(meta.usage or ("/" .. cmd), 140),
        examples = sanitize_list(meta.examples, 4, 140),
        aliases = sanitize_list(meta.aliases, 6, 32),
        args = sanitize_args(meta.args),
        restricted = meta.restricted == true,
        required_ace = meta.required_ace and trim_str(meta.required_ace, 96):lower() or nil,
    }

    registered_meta[resource .. ":" .. cmd] = entry
    if type(TriggerEvent) == "function" then
        TriggerEvent("am:palette:register_meta", entry)
    end
    return true
end

--- Removes all palette metadata entries owned by `resource_name` and advances its generation.
function UnregisterResourceCommandMetadata(resource_name)
    local res = trim_str(resource_name, 48):lower()
    if res == "" then
        return
    end
    local prefix = res .. ":"
    for key in pairs(registered_meta) do
        if key:sub(1, #prefix) == prefix then
            registered_meta[key] = nil
        end
    end
    resource_generations[res] = (resource_generations[res] or 0) + 1
    if type(TriggerEvent) == "function" then
        TriggerEvent("am:palette:resource_stopped", res, resource_generations[res])
    end
end

--- Returns a shallow snapshot of metadata registered via this bridge.
function GetRegisteredCommandMetadata()
    local copy = {}
    for k, v in pairs(registered_meta) do
        copy[k] = v
    end
    return copy
end

-- Configurable keybind (`F3` by default to avoid conflicting with `F2` Freeroam Menu,
-- remappable via `<data-mp>\keybinds.json` / `F8 bind`).
if type(RegisterKeyMapping) == "function" then
    RegisterKeyMapping("+am_command_palette", "Open Command Palette", "keyboard", "F3")
end

if type(RegisterCommand) == "function" then
    RegisterCommand("+am_command_palette", function(_src, _args)
        if type(TriggerEvent) == "function" then
            TriggerEvent("am:palette:toggle")
        end
    end, false)

    RegisterCommand("palette", function(_src, _args)
        if type(TriggerEvent) == "function" then
            TriggerEvent("am:palette:toggle")
        end
    end, false)
end

-- Automatic cleanup & generation advancement when resources stop or hot-reload.
if type(AddEventHandler) == "function" then
    AddEventHandler("cta:resource_stopped", function(resource_name)
        UnregisterResourceCommandMetadata(resource_name)
    end)

    AddEventHandler("cta:resource_hot_reload", function(resource_name)
        UnregisterResourceCommandMetadata(resource_name)
    end)

    AddEventHandler("am:palette:register", function(command_name, meta)
        RegisterCommandMetadata(command_name, meta)
    end)
end

-- Self-document the built-in `/palette` command for the catalog.
RegisterCommandMetadata("palette", {
    resource = "americasm-core-ui",
    category = "Interface",
    description = "Open or close the Universal Command Palette",
    usage = "/palette",
    examples = { "/palette" },
    aliases = { "cmd", "commands" },
})
