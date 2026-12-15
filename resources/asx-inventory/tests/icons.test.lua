-- Item icon definitions, vendored SVG files, manifest declarations and snapshot icon fields.
local function inv(name, ...)
    local r = Test.callServerExport("asx-inventory", name, ...)
    if type(r) == "table" and type(r.ok) == "boolean" then
        return r.ok, r.ok and r.value or r.error
    end
    return r
end

local function readFile(path)
    local f = io.open(path, "rb")
    if not f then
        return nil
    end
    local data = f:read("*a")
    f:close()
    return data
end

local function findInventoryRoot()
    local candidates = {
        "resources/asx-inventory",
        ".",
        "..",
    }
    for _, base in ipairs(candidates) do
        local manifest = readFile(base .. "/resource.toml")
        if manifest and manifest:find('name = "asx-inventory"', 1, true) then
            return base, manifest
        end
    end
    return nil, nil
end

local root, manifest = findInventoryRoot()
Test.assert(root ~= nil and manifest ~= nil, "could locate resources/asx-inventory/resource.toml")

local items = inv("GetItems")
Test.assert(type(items) == "table", "GetItems returned a table")

local count = 0
local usedIcons = {}

local function checkSvg(iconFile, context)
    Test.assert(type(iconFile) == "string" and iconFile ~= "", context .. " must have a non-empty icon")
    Test.assert(iconFile:match("^[a-z0-9][a-z0-9_%-]*%.svg$") ~= nil, context .. " icon must be a safe .svg filename: " .. tostring(iconFile))

    local relPath = "ui/icons/" .. iconFile
    local svg = readFile(root .. "/" .. relPath)
    Test.assert(svg ~= nil and #svg > 0, context .. " icon file missing: " .. relPath)
    Test.assert(svg:find('viewBox="0 0 24 24"', 1, true) ~= nil, relPath .. " must use 24x24 viewBox")
    Test.assert(svg:find('fill="none"', 1, true) ~= nil, relPath .. " must use fill=\"none\"")
    Test.assert(svg:find('stroke="currentColor"', 1, true) ~= nil, relPath .. " must use stroke=\"currentColor\"")
    Test.assert(svg:find('stroke-width="1.75"', 1, true) ~= nil, relPath .. " must use stroke-width=\"1.75\"")
    Test.assert(svg:find('stroke-linecap="round"', 1, true) ~= nil, relPath .. " must use round linecap")
    Test.assert(svg:find('stroke-linejoin="round"', 1, true) ~= nil, relPath .. " must use round linejoin")
    Test.assert(svg:lower():find("<script", 1, true) == nil, relPath .. " must not contain scripts")
    Test.assert(manifest:find('"' .. relPath .. '"', 1, true) ~= nil, relPath .. " must be listed in resource.toml [nui] files")
end

for name, def in pairs(items) do
    count = count + 1
    Test.assert(type(def) == "table", "item " .. tostring(name) .. " must be a table")
    checkSvg(def.icon, "item '" .. tostring(name) .. "'")
    usedIcons[def.icon] = true
end

Test.assert(count >= 24, "expected at least 24 items in ASXItems, got " .. tostring(count))

-- Generic fallback icon must exist and match the same style.
checkSvg("package.svg", "fallback icon")
usedIcons["package.svg"] = true

-- Shared UI icon helper must be declared, keep items.lua as the single item->icon source of truth,
-- and never fetch unlisted override files outside [nui] files.
Test.assert(manifest:find('"ui/icons.js"', 1, true) ~= nil, "ui/icons.js must be listed in resource.toml [nui] files")
local iconsJs = readFile(root .. "/ui/icons.js")
Test.assert(iconsJs ~= nil and #iconsJs > 0, "ui/icons.js must exist")
Test.assert(iconsJs:find("DEFAULT_ITEM_ICONS", 1, true) == nil, "ui/icons.js must not duplicate item->icon map (DEFAULT_ITEM_ICONS)")
for _, def in pairs(items) do
    Test.assert(iconsJs:find('"' .. def.icon .. '"', 1, true) == nil, "ui/icons.js must not hardcode item icon " .. def.icon .. "; items.lua is the single source of truth")
end
Test.assert(iconsJs:find('"package.svg"', 1, true) ~= nil, "ui/icons.js must keep package.svg fallback")
Test.assert(iconsJs:find("fetch(", 1, true) == nil, "ui/icons.js must not fetch unlisted icon paths")
Test.assert(iconsJs:find("icons/custom", 1, true) == nil, "ui/icons.js must not probe unlisted ui/icons/custom/")
Test.assert(iconsJs:find("asx_icon_dir", 1, true) == nil, "ui/icons.js must not reference removed asx_icon_dir")

local clientLua = readFile(root .. "/client/main.lua")
local serverLua = readFile(root .. "/server/main.lua")
Test.assert(clientLua ~= nil and clientLua:find("asx_icon_dir", 1, true) == nil, "client/main.lua must not reference removed asx_icon_dir")
Test.assert(serverLua ~= nil and serverLua:find("asx_icon_dir", 1, true) == nil, "server/main.lua must not reference removed asx_icon_dir")

local invCss = readFile(root .. "/ui/style.css")
Test.assert(invCss ~= nil and invCss:find("var(--brand-hi,", 1, true) == nil, "asx-inventory/ui/style.css must not use fallback literal in var(--brand-hi)")
Test.assert(invCss:find("var(--brand-hi)", 1, true) ~= nil, "asx-inventory/ui/style.css must reference var(--brand-hi)")

local shopCss = readFile(root .. "/../asx-shops/ui/style.css")
if shopCss then
    Test.assert(shopCss:find("var(--brand-hi,", 1, true) == nil, "asx-shops/ui/style.css must not use fallback literal in var(--brand-hi)")
    Test.assert(shopCss:find("var(--brand-hi)", 1, true) ~= nil, "asx-shops/ui/style.css must reference var(--brand-hi)")
end

local invAppJs = readFile(root .. "/ui/app.js")
Test.assert(invAppJs ~= nil and invAppJs:find("setIconDir", 1, true) == nil, "asx-inventory/ui/app.js must not call removed setIconDir")
local shopAppJs = readFile(root .. "/../asx-shops/ui/app.js")
if shopAppJs then
    Test.assert(shopAppJs:find("setIconDir", 1, true) == nil, "asx-shops/ui/app.js must not call removed setIconDir")
end

-- Only used SVGs (plus package.svg) should be declared in resource.toml under ui/icons/.
for file in manifest:gmatch('"ui/icons/([a-z0-9_%-]+%.svg)"') do
    Test.assert(usedIcons[file] == true, "unused icon declared in resource.toml: ui/icons/" .. file)
end

-- License file must live beside the vendored icons.
local license = readFile(root .. "/ui/icons/LICENSE")
Test.assert(license ~= nil and license:find("ISC License", 1, true) ~= nil, "ui/icons/LICENSE must contain ISC License")
