-- Extended ESX item & weapon parity tests (runs with asx-inventory loaded).
local function core(name, ...)
    local r = Test.callServerExport("asx-core", name, ...)
    if type(r) == "table" and type(r.ok) == "boolean" then
        return r.ok, r.ok and r.value or r.error
    end
    return r
end

Test.advanceTicks(30, 50)
Test.connectPlayer(61, "EsxItems", "cta:0000000000000e61")
local okC, cid = core("CreateCharacter", 61, { firstname = "Fay", lastname = "Item", dob = "1991-03-03", sex = "f", height = 166, slot = 1 })
Test.assert(okC == true, "char created: " .. tostring(cid))
Test.assert(core("LoadCharacter", 61, cid) == true, "char loaded")
Test.advanceTicks(2, 50)

-- Split across server ticks so each stays within asx-inventory's 8 DB calls/tick budget.
local r1 = Test.callServerExport("asx-compat-esx", "ParityTest", 61, "items_inv")
Test.assert(r1.ok == true, "esx items_inv parity: " .. table.concat(r1.failures or {}, "; "))
Test.assert(r1.checks >= 25, "all items_inv checks ran: " .. tostring(r1.checks))

Test.advanceTicks(2, 50)
local r2 = Test.callServerExport("asx-compat-esx", "ParityTest", 61, "items_weapons")
Test.assert(r2.ok == true, "esx items_weapons parity: " .. table.concat(r2.failures or {}, "; "))
Test.assert(r2.checks >= 18, "all items_weapons checks ran: " .. tostring(r2.checks))
