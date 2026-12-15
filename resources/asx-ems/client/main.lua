-- /treat for medics and the hospital check-in point. Requests only; the server decides.

local function treat()
    CreateThread(function()
        local r = lib.callback.await("asx:ems:treat")
        if type(r) == "table" and r.ok then
            local text = (r.treated == "revived" and "Revived " or "Treated ") .. r.name
            if r.billed > 0 then
                text = text .. (" · billed $%d"):format(r.billed)
            end
            lib.notify({ title = "EMS", description = text, type = "success" })
        else
            lib.notify({ title = "EMS", description = type(r) == "table" and r.error or "Try again", type = "error" })
        end
    end)
end
RegisterCommand("treat", treat, false)

local function checkin()
    CreateThread(function()
        local r = lib.callback.await("asx:ems:checkin")
        if type(r) == "table" and r.ok then
            lib.notify({ title = "Hospital", description = ("Treated · $%d from your bank"):format(r.fee), type = "success" })
        else
            lib.notify({ title = "Hospital", description = type(r) == "table" and r.error or "Try again", type = "error" })
        end
    end)
end

local h = ASXEmsConfig.checkin
if type(lib.blips) == "table" then
    lib.blips.add({ x = h.x, y = h.y, z = h.z, label = h.label })
end
if type(lib.target) == "table" and type(lib.target.addSphereZone) == "function" then
    lib.target.addSphereZone({
        coords = { x = h.x, y = h.y, z = h.z }, radius = 2.0, distance = h.reach, label = h.label,
        drawMarker = true, prompt = "[E] Check in",
        options = { { name = "asx_ems_checkin", label = "Check in", onSelect = checkin } },
    })
end
