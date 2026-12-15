-- Character selection: private world while choosing, cards with playtime and last place,
-- play, typed-name delete, /logout back to the screen.
local function pause(seconds)
    local t = os.clock()
    while os.clock() - t < seconds do end
end
local function call(src, name, ...)
    pause(1.1)
    Test.advanceTicks(1, 50)
    local ok, res = Test.awaitCallback(src, name, ...)
    Test.assert(ok, name .. " raised: " .. tostring(res))
    if type(res) == "table" and res.__asxParts ~= nil then
        res = Test.callServerExport(res.from, "AsxWirePeek", res.__asxParts)
    end
    return res
end
local function core(name, ...)
    local r = Test.callServerExport("asx-core", name, ...)
    if type(r) == "table" and type(r.ok) == "boolean" then
        return r.ok, r.ok and r.value or r.error
    end
    return r
end

Test.advanceTicks(30, 50)
Test.setLocalPlayerPos(-5329.7, 3437.0, 67.0) -- Harbor Medical
Test.connectPlayer(1, "Chooser", "cta:00000000000000d1")

local r = call(1, "asx:multichar:list")
Test.assert(r.error == nil, "list: " .. tostring(r.error))
Test.assertEq(#r.characters, 0, "no characters yet")
Test.assertEq(r.selectionBucket, 20001, "selection bucket of player 1")
Test.assertEq(Test.callServerExport("asx-multichar", "IsSelecting", 1), true, "selecting")
Test.assertEq(Test.callServerExport("asx-multichar", "RoutingBucketOf", 1), 20001, "chooses in a world of their own")

local _, a = core("CreateCharacter", 1, { firstname = "Ada", lastname = "Stone", dob = "1990-01-01", sex = "f", height = 170, slot = 1 })
local _, b = core("CreateCharacter", 1, { firstname = "Ben", lastname = "Hart", dob = "1990-01-01", sex = "m", height = 180, slot = 2 })
r = call(1, "asx:multichar:list")
Test.assertEq(#r.characters, 2, "two cards")
Test.assertEq(r.characters[1].firstname, "Ada", "slot order")
Test.assertEq(r.characters[1].playtime, 0, "no playtime yet")
Test.assert(r.characters[1].place == nil, "no last place before playing")

r = call(1, "asx:multichar:select", "nope")
Test.assert(not r.ok, "unknown character refused")
r = call(1, "asx:multichar:select", b)
Test.assert(r.ok, "play Ben: " .. tostring(r.error))
Test.assertEq(Test.callServerExport("asx-multichar", "IsSelecting", 1), false, "selection over")
r = call(1, "asx:multichar:select", a)
Test.assert(not r.ok and r.error == "not selecting", "cannot switch without /logout")

-- Play a while at Harbor Medical, then log out: the card shows the time and the place.
Test.connectPlayer(9, "Spare", "cta:00000000000000d9") -- the server reads positions as players join
Test.advanceTicks(5, 50)
local t = os.time()
while os.time() - t < 2 do end
core("UnloadCharacter", 1, "switch")
r = call(1, "asx:multichar:list")
local ben = r.characters[2]
Test.assert(ben.playtime >= 2, "playtime counted: " .. tostring(ben.playtime))
Test.assertEq(ben.place, "Harbor Medical", "last place on the card, position saved: " .. tostring(ben.hasPosition))
Test.assert(ben.lastPlayed > 0, "last played set")

-- Delete needs the full name typed back.
r = call(1, "asx:multichar:delete", a, "Ada")
Test.assert(not r.ok and r.error == "type the full name to confirm", "half a name refused")
r = call(1, "asx:multichar:delete", a, "  ada STONE ")
Test.assert(r.ok and #r.list.characters == 1, "deleted: " .. tostring(r.error))
r = call(1, "asx:multichar:delete", b, "Ada Stone")
Test.assert(not r.ok, "deleted character is gone")

-- Another player cannot delete or play my character.
Test.connectPlayer(2, "Other", "cta:00000000000000d2")
call(2, "asx:multichar:list")
r = call(2, "asx:multichar:select", b)
Test.assert(not r.ok, "not someone else's character")
r = call(2, "asx:multichar:delete", b, "Ben Hart")
Test.assert(not r.ok and r.error == "unknown character", "cannot delete someone else's character")

-- Requests outside selection are refused.
r = call(1, "asx:multichar:select", b)
Test.assert(r.ok, "play Ben again")
r = call(1, "asx:multichar:delete", b, "Ben Hart")
Test.assert(not r.ok and r.error == "not selecting", "no deleting while playing")
