-- asx-core client: the local character as the server last sent it. Other resources get the same
-- data through imports.lua (ASX.GetPlayerData) or these exports.

exports("GetPlayerData", function()
    return ASX.PlayerData
end)

exports("IsPlayerLoaded", function()
    return ASX.PlayerLoaded == true
end)
