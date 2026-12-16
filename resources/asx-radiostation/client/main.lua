-- asx-radiostation client.
--
-- Puts the server's own 24/7 station on the radio wheel. Everything else is the client's own
-- car radio sync: anyone in a car picks the station on the wheel like any other, and everyone
-- in and around that car hears it.

-- Named again once the client is running: a call made while the resource loads can come
-- before the game is ready for it.
local function nameStation()
    if not SetCustomRadioStation(RadioConfig.Name, RadioConfig.Url, RadioConfig.Volume, RadioConfig.Picture) then
        print("asx-radiostation: the station name, address or picture in shared/config.lua is not valid")
        return false
    end
    return true
end

if nameStation() then
    CreateThread(function()
        Wait(2000)
        nameStation()
    end)
end
