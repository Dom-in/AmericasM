-- /drawdemo: per-frame drawing for 10 seconds. Everything below is drawn again every tick
-- (Wait(0)); what a tick draws stays on screen until the next tick replaces it.
--   top left:  a dark box with a two-line, colour-coded HUD line on it
--   top right: a right-aligned line filled in from a text entry template
--   player:    text on a small box above the head (World3dToScreen2d) and a label beside the
--              player through SetDrawOrigin; both follow the camera smoothly

local entries = {}
local demoRunning = false
local demoToken = 0

-- Named text entries for BeginTextCommandDisplayText (`~a~` / `~1~` take the components).
function GetLabelText(name)
    return entries[name] or "NULL"
end

local function drawText3D(x, y, z, text)
    local onScreen, sx, sy = World3dToScreen2d(x, y, z)
    if not onScreen then
        return
    end
    SetTextScale(0.35, 0.35)
    SetTextFont(4)
    SetTextColour(255, 255, 255, 215)
    SetTextCentre(true)
    SetTextOutline()
    BeginTextCommandDisplayText('STRING')
    AddTextComponentString(text)
    EndTextCommandDisplayText(sx, sy)
    DrawRect(sx, sy + 0.0125, 0.015 + string.len(text) / 370, 0.03, 41, 11, 41, 150)
end

RegisterCommand('drawdemo', function()
    local w, h = GetActiveScreenResolution()
    BeginTextCommandGetWidth('STRING')
    AddTextComponentString('AmericasM draw demo')
    local width = EndTextCommandGetWidth(true)
    print(('[draw-demo] start: screen %dx%d aspect %.2f width %.3f'):format(w, h, GetAspectRatio(false), width))
    entries.DRAWDEMO_LEFT = 'Player ~a~, ~y~~1~~s~ seconds left'
    demoToken = demoToken + 1
    local myToken = demoToken
    demoRunning = true
    CreateThread(function()
        local ends = GetGameTimer() + 10000
        local frames = 0
        while demoRunning and demoToken == myToken and GetGameTimer() < ends do
            local left = math.ceil((ends - GetGameTimer()) / 1000)
            -- HUD line on a box, top left.
            DrawRect(0.13, 0.05, 0.24, 0.07, 0, 0, 0, 150)
            SetTextFont(4)
            SetTextScale(0.0, 0.45)
            SetTextColour(255, 255, 255, 255)
            SetTextDropShadow()
            BeginTextCommandDisplayText('STRING')
            AddTextComponentString('~g~AmericasM~s~ draw demo ~r~red ~b~blue~n~~w~second line')
            EndTextCommandDisplayText(0.02, 0.02)
            -- Right-aligned line from a text entry, top right.
            SetTextFont(0)
            SetTextScale(0.0, 0.4)
            SetTextRightJustify(true)
            SetTextWrap(0.0, 0.98)
            BeginTextCommandDisplayText('DRAWDEMO_LEFT')
            AddTextComponentSubstringPlayerName(tostring(GetLocalPlayerServerId() or '?'))
            AddTextComponentInteger(left)
            EndTextCommandDisplayText(0.5, 0.03)
            -- Text above the player and a label beside them.
            local x, y, z = GetPlayerCoords()
            if x then
                drawText3D(x, y, z + 1.1, ('~y~3D text~s~ %d s'):format(left))
                SetDrawOrigin(x + 1.0, y, z, 0)
                SetTextCentre(true)
                SetTextColour(120, 200, 255, 255)
                SetTextOutline()
                BeginTextCommandDisplayText('STRING')
                AddTextComponentString('draw origin')
                EndTextCommandDisplayText(0.0, 0.0)
                ClearDrawOrigin()
            end
            frames = frames + 1
            Wait(0)
        end
        if demoToken == myToken then
            demoRunning = false
        end
        print(('[draw-demo] done after %d frames'):format(frames))
    end)
end, false)

if type(AddEventHandler) == "function" then
    AddEventHandler("onResourceStop", function(resName)
        if resName == "americasm-draw-demo" then
            demoRunning = false
            demoToken = demoToken + 1
            if type(ClearDrawOrigin) == "function" then
                pcall(ClearDrawOrigin)
            end
        end
    end)
end

if type(exports) == "function" or type(exports) == "table" then
    exports("IsDemoRunning", function()
        return demoRunning
    end)
end
