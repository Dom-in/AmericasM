-- Development checks: what big replies and events look like once they reach this client.
local got = { pushedParts = 0 }

-- Parts must be fetched by request; any part pushed as an event would be counted here.
RegisterNetEvent("asx:wire:asx-integration", function()
    got.pushedParts = got.pushedParts + 1
end)

RegisterNetEvent("asx:integration:pushed", function(data, extra)
    got.pushed = type(data) == "table" and type(data.rows) == "table" and #data.rows or -1
    got.pushedLast = type(data) == "table" and data.rows and data.rows[#data.rows] and data.rows[#data.rows].note
    got.extra = extra
end)

RegisterNetEvent("asx:integration:ask", function(n)
    CreateThread(function()
        local res, err = lib.callback.await("asx:integration:big", n)
        got.reply = type(res) == "table" and type(res.rows) == "table" and #res.rows or tostring(err)
        got.replyCount = type(res) == "table" and res.rows and res.rows[n] and res.rows[n].count
    end)
end)

exports("Received", function()
    return got
end)
