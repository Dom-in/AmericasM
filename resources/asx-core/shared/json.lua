-- Small JSON codec for the values ASX stores (metadata, skin, positions). The scripting VM has no
-- built-in json table, and functions cannot be shared between resources, so each ASX VM carries its
-- own copy. Encodes nil/boolean/number/string/table; arrays are tables with keys 1..n.

if ASXJson ~= nil then
    return
end

local escapes = { ['"'] = '\\"', ["\\"] = "\\\\", ["\b"] = "\\b", ["\f"] = "\\f", ["\n"] = "\\n", ["\r"] = "\\r", ["\t"] = "\\t" }

local function encodeString(s)
    return '"' .. s:gsub('[%c"\\]', function(c)
        return escapes[c] or ("\\u%04x"):format(c:byte())
    end) .. '"'
end

local function isArray(t)
    local n = 0
    for k in pairs(t) do
        if math.type(k) ~= "integer" or k < 1 then
            return false
        end
        n = n + 1
    end
    for i = 1, n do
        if t[i] == nil then
            return false
        end
    end
    return true, n
end

local encodeValue

local function encodeTable(t, depth)
    if depth > 16 then
        error("json: nested too deep", 0)
    end
    local arr, n = isArray(t)
    local parts = {}
    if arr and n > 0 then
        for i = 1, n do
            parts[i] = encodeValue(t[i], depth + 1)
        end
        return "[" .. table.concat(parts, ",") .. "]"
    end
    local keys = {}
    for k in pairs(t) do
        if type(k) ~= "string" and type(k) ~= "number" then
            error("json: object keys must be strings", 0)
        end
        keys[#keys + 1] = tostring(k)
    end
    table.sort(keys)
    for i, k in ipairs(keys) do
        local v = t[k]
        if v == nil then
            v = t[tonumber(k)]
        end
        parts[i] = encodeString(k) .. ":" .. encodeValue(v, depth + 1)
    end
    return "{" .. table.concat(parts, ",") .. "}"
end

encodeValue = function(v, depth)
    local kind = type(v)
    if kind == "nil" then
        return "null"
    elseif kind == "boolean" then
        return v and "true" or "false"
    elseif kind == "number" then
        if v ~= v or v == math.huge or v == -math.huge then
            error("json: number is not finite", 0)
        end
        if math.type(v) == "integer" then
            return tostring(v)
        end
        return ("%.14g"):format(v)
    elseif kind == "string" then
        return encodeString(v)
    elseif kind == "table" then
        return encodeTable(v, depth)
    end
    error("json: cannot encode a " .. kind, 0)
end

local function decodeError(str, pos, msg)
    error(("json: %s at %d"):format(msg, pos), 0)
end

local function skip(str, pos)
    return str:find("[^ \t\r\n]", pos) or #str + 1
end

local decodeValue

local function decodeString(str, pos)
    local out, i = {}, pos + 1
    while true do
        local c = str:sub(i, i)
        if c == "" then
            decodeError(str, i, "unterminated string")
        elseif c == '"' then
            return table.concat(out), i + 1
        elseif c == "\\" then
            local e = str:sub(i + 1, i + 1)
            local map = { b = "\b", f = "\f", n = "\n", r = "\r", t = "\t", ['"'] = '"', ["\\"] = "\\", ["/"] = "/" }
            if map[e] then
                out[#out + 1] = map[e]
                i = i + 2
            elseif e == "u" then
                local hex = str:sub(i + 2, i + 5)
                local code = tonumber(hex, 16)
                if code == nil or #hex ~= 4 then
                    decodeError(str, i, "bad unicode escape")
                end
                out[#out + 1] = utf8.char(code)
                i = i + 6
            else
                decodeError(str, i, "bad escape")
            end
        else
            local j = str:find('["\\]', i) or #str + 1
            out[#out + 1] = str:sub(i, j - 1)
            i = j
        end
    end
end

decodeValue = function(str, pos, depth)
    if depth > 32 then
        decodeError(str, pos, "nested too deep")
    end
    pos = skip(str, pos)
    local c = str:sub(pos, pos)
    if c == "{" then
        local obj = {}
        pos = skip(str, pos + 1)
        if str:sub(pos, pos) == "}" then
            return obj, pos + 1
        end
        while true do
            pos = skip(str, pos)
            if str:sub(pos, pos) ~= '"' then
                decodeError(str, pos, "expected a key")
            end
            local key
            key, pos = decodeString(str, pos)
            pos = skip(str, pos)
            if str:sub(pos, pos) ~= ":" then
                decodeError(str, pos, "expected ':'")
            end
            obj[key], pos = decodeValue(str, pos + 1, depth + 1)
            pos = skip(str, pos)
            local d = str:sub(pos, pos)
            if d == "}" then
                return obj, pos + 1
            elseif d ~= "," then
                decodeError(str, pos, "expected ',' or '}'")
            end
            pos = pos + 1
        end
    elseif c == "[" then
        local arr, n = {}, 0
        pos = skip(str, pos + 1)
        if str:sub(pos, pos) == "]" then
            return arr, pos + 1
        end
        while true do
            n = n + 1
            arr[n], pos = decodeValue(str, pos, depth + 1)
            pos = skip(str, pos)
            local d = str:sub(pos, pos)
            if d == "]" then
                return arr, pos + 1
            elseif d ~= "," then
                decodeError(str, pos, "expected ',' or ']'")
            end
            pos = pos + 1
        end
    elseif c == '"' then
        return decodeString(str, pos)
    elseif str:sub(pos, pos + 3) == "true" then
        return true, pos + 4
    elseif str:sub(pos, pos + 4) == "false" then
        return false, pos + 5
    elseif str:sub(pos, pos + 3) == "null" then
        return nil, pos + 4
    end
    -- The sandbox caps pattern quantifiers, so take the run of number characters and let
    -- tonumber judge it.
    local stop = str:find("[^%d%.eE+-]", pos) or #str + 1
    local n = tonumber(str:sub(pos, stop - 1))
    if n == nil then
        decodeError(str, pos, "unexpected character")
    end
    return math.tointeger(n) or n, stop
end

ASXJson = {}

--- Encodes a value; errors on functions, cycles deeper than 16 levels or non-finite numbers.
function ASXJson.encode(v)
    return encodeValue(v, 0)
end

--- Decodes text; returns nil, err instead of raising.
function ASXJson.decode(str)
    if type(str) ~= "string" then
        return nil, "json: not a string"
    end
    local ok, v, pos = pcall(decodeValue, str, 1, 0)
    if not ok then
        return nil, v
    end
    if skip(str, pos) <= #str then
        return nil, "json: trailing characters"
    end
    return v
end
