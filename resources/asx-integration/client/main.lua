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
    got.fetches = ASX.wireFetches or 0
    return got
end)

-- For torture tests: many requests in flight at once.
local burst = {}
exports("Burst", function(calls)
    burst = {}
    for i, c in ipairs(type(calls) == "table" and calls or {}) do
        CreateThread(function()
            local res = lib.callback.await(c[1], table.unpack(c[2] or {}))
            burst[i] = type(res) == "table" and res or { ok = false, error = "no reply" }
        end)
    end
    return true
end)
exports("BurstResults", function()
    return burst
end)
