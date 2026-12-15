-- Input validation shared by asx-core (the trust boundary) and the ASX interfaces (early feedback).

ASXValidate = {}

ASXValidate.ACCOUNTS = { cash = true, bank = true, black_money = true }

--- A money amount: finite integer in lo..hi. Returns the integer or nil.
function ASXValidate.amount(v, lo, hi)
    local n = tonumber(v)
    if n == nil or n ~= n or n == math.huge or n == -math.huge then
        return nil
    end
    n = math.tointeger(n)
    if n == nil or n < (lo or 1) or n > (hi or ASXConfig.maxAmountPerCall) then
        return nil
    end
    return n
end

function ASXValidate.account(v)
    return type(v) == "string" and ASXValidate.ACCOUNTS[v] == true
end

local function trim(s)
    return (s:gsub("^%s+", ""):gsub("%s+$", ""):gsub("%s+", " "))
end

local function hasBlockedWord(name)
    local lower = " " .. name:lower():gsub("[^%a]", " ") .. " "
    for _, w in ipairs(ASXConfig.blockedNameWords or {}) do
        if lower:find(" " .. w:lower() .. " ", 1, true) then
            return true
        end
    end
    return false
end

--- Letters, spaces, hyphens and apostrophes; 2..24 characters; starts with a letter.
local function cleanName(v, label)
    if type(v) ~= "string" then
        return nil, label .. " is required"
    end
    local s = trim(v)
    if #s < 2 or #s > 24 then
        return nil, label .. " must be 2 to 24 characters"
    end
    if not s:match("^%a[%a '%-]*$") then
        return nil, label .. " may only use letters, spaces, hyphens and apostrophes"
    end
    if hasBlockedWord(s) then
        return nil, label .. " is not allowed"
    end
    -- "jOHN" -> "John", "mc-donald" -> "Mc-Donald"
    s = s:lower():gsub("(%a)([%a']*)", function(a, b)
        return a:upper() .. b
    end)
    return s
end

--- Today's UTC date. The game sandbox offers os.time but not os.date, so the calendar date is
--- worked out from the day count (civil-from-days, proleptic Gregorian).
local function currentYear()
    local days = math.floor(os.time() / 86400)
    local z = days + 719468
    local era = math.floor(z / 146097)
    local doe = z - era * 146097
    local yoe = math.floor((doe - math.floor(doe / 1460) + math.floor(doe / 36524) - math.floor(doe / 146096)) / 365)
    local doy = doe - (365 * yoe + math.floor(yoe / 4) - math.floor(yoe / 100))
    local mp = math.floor((5 * doy + 2) / 153)
    local d = doy - math.floor((153 * mp + 2) / 5) + 1
    local m = mp < 10 and mp + 3 or mp - 9
    local y = yoe + era * 400 + (m <= 2 and 1 or 0)
    return y, m, d
end

--- YYYY-MM-DD, a real calendar date, age 18..100.
local function cleanDob(v)
    if type(v) ~= "string" then
        return nil, "date of birth is required"
    end
    local y, m, d = v:match("^(%d%d%d%d)%-(%d%d)%-(%d%d)$")
    y, m, d = tonumber(y), tonumber(m), tonumber(d)
    if not y or m < 1 or m > 12 or d < 1 then
        return nil, "date of birth must be YYYY-MM-DD"
    end
    local days = { 31, (y % 4 == 0 and (y % 100 ~= 0 or y % 400 == 0)) and 29 or 28, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31 }
    if d > days[m] then
        return nil, "date of birth is not a real date"
    end
    local cy, cm, cd = currentYear()
    local age = cy - y - (((cm < m) or (cm == m and cd < d)) and 1 or 0)
    if age < 18 or age > 100 then
        return nil, "age must be 18 to 100"
    end
    return ("%04d-%02d-%02d"):format(y, m, d)
end

--- Validates new-character input. Returns a clean table or nil, err.
function ASXValidate.character(data)
    if type(data) ~= "table" then
        return nil, "missing character data"
    end
    local first, err = cleanName(data.firstname, "First name")
    if not first then
        return nil, err
    end
    local last
    last, err = cleanName(data.lastname, "Last name")
    if not last then
        return nil, err
    end
    local dob
    dob, err = cleanDob(data.dob)
    if not dob then
        return nil, err
    end
    local sex = data.sex
    if sex ~= "m" and sex ~= "f" and sex ~= "x" then
        return nil, "choose a sex"
    end
    local height = math.tointeger(tonumber(data.height))
    if height == nil or height < 120 or height > 230 then
        return nil, "height must be 120 to 230 cm"
    end
    return { firstname = first, lastname = last, dob = dob, sex = sex, height = height }
end
