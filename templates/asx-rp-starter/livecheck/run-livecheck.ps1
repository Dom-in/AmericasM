#Requires -Version 7
# ASX in-game check: starts a test server and one hidden, muted game client, lets asx-livecheck walk
# the whole roleplay flow, restarts the client once to check that everything was saved, then stops
# only the processes it started. See docs/ASX_INGAME_PASS.md.
param(
    # Folder with server\server.toml (asx_livecheck = "1"); captures, logs and data go here too.
    [Parameter(Mandatory)] [string]$Stage,
    [Parameter(Mandatory)] [string]$ServerExe,
    # Program that starts the game (its first argument is "run <game exe>").
    [Parameter(Mandatory)] [string]$GameHost,
    [Parameter(Mandatory)] [string]$GameExe,
    [string]$Server = '127.0.0.1:30210',
    [int]$Minutes = 14,
    # Optional shared lock file: when given, its holder must equal -Holder.
    [string]$LockFile = '',
    [string]$Holder = ''
)
$ErrorActionPreference = 'Continue'
if ($LockFile) {
    $lock = Get-Content $LockFile -Raw | ConvertFrom-Json
    if ($lock.holder -ne $Holder) { "lock is held by '$($lock.holder)', not '$Holder'"; exit 1 }
}
Add-Type -Path "$PSScriptRoot\Hide.cs"

$stamp = (Get-Date).ToUniversalTime().ToString('yyyyMMdd-HHmmss')
$out = Join-Path $Stage "runs\run-$stamp"
New-Item -ItemType Directory -Force $out, "$Stage\cap" | Out-Null
function Write-Run([string]$line) { "$((Get-Date).ToUniversalTime().ToString('HH:mm:ss')) $line" | Tee-Object -Append -FilePath "$out\run.log" }

# Fresh database for this run; the previous one is kept beside it.
$old = "$Stage\server\db-before-$stamp"; New-Item -ItemType Directory -Force $old | Out-Null
Get-ChildItem "$Stage\server\americasm.db*" -ErrorAction SilentlyContinue | Move-Item -Destination $old

$srv = Start-Process -FilePath $ServerExe -ArgumentList '--config', 'server.toml' -WorkingDirectory "$Stage\server" `
    -WindowStyle Hidden -PassThru -RedirectStandardOutput "$out\server.out.log" -RedirectStandardError "$out\server.err.log"
Write-Run "server pid $($srv.Id)"
# The server outranks the game so its 2 ms request budget is not eaten by a loading game.
try { $srv.PriorityClass = 'AboveNormal' } catch {}
$deadline = (Get-Date).AddSeconds(90)
while (-not (Select-String -Path "$out\server.out.log", "$out\server.err.log" -Pattern 'schema ready' -Quiet -ErrorAction SilentlyContinue)) {
    if ((Get-Date) -gt $deadline -or $srv.HasExited) { Stop-Process -Id $srv.Id -Force -ErrorAction SilentlyContinue; Write-Run 'server did not become ready'; exit 1 }
    Start-Sleep -Milliseconds 500
}
Write-Run 'server ready'

$env:AMERICASM_MP = '1'
$env:AMERICASM_SERVER = $Server
$env:AMERICASM_NICK = 'AsxCheck'
$env:AMERICASM_DATA_DIR = "$Stage\data-mp"
$env:AMERICASM_LOG_DIR = "$Stage\logs"
$env:AMERICASM_APPDATA_DIR = "$Stage\appdata"
$env:AMERICASM_QA_CAPTURE_DIR = "$Stage\cap"
$env:LARP_RESOLUTION = '1280x720'
$env:LARP_DISPLAY_MODE = 'windowed'
$env:SDL_VIDEO_WINDOW_POS = '-32000,-32000'
$env:LARP_DS_HAPTICS = '0'; $env:LARP_DS_TRIGGERS = '0'; $env:LARP_DUALSENSE = '0'
$env:LARP_CACHE_DIR = "$Stage\cache"
$env:LARP_DATA_DIR = "$Stage\data-mp"
# Light on the PC: capped frame rate, lower textures, no upscaler.
$env:LARP_FRAME_RATE = '30'
$env:LARP_TEXTURE_DETAIL = '2 levels down'
$env:LARP_UPSCALER = 'off'

$started = New-Object 'System.Collections.Generic.HashSet[int]'
function Get-Tree([int]$root) {
    $all = Get-CimInstance Win32_Process | Select-Object ProcessId, ParentProcessId
    $set = New-Object 'System.Collections.Generic.HashSet[int]'; [void]$set.Add($root)
    do { $n = $set.Count; foreach ($p in $all) { if ($set.Contains([int]$p.ParentProcessId)) { [void]$set.Add([int]$p.ProcessId) } } } while ($set.Count -ne $n)
    foreach ($p in $set) { [void]$started.Add($p) }
    return , $set
}
# 4 cores (the top four of 32) and below-normal priority, so the user's own game stays smooth.
# [long] first: 0xF0000000 as a plain literal is a negative int32 and would be ignored.
$Affinity = [IntPtr][long]4026531840
function Set-Light([int]$id) {
    try { $p = Get-Process -Id $id; if ($p.PriorityClass -ne 'BelowNormal') { $p.PriorityClass = 'BelowNormal' }; if ($p.ProcessorAffinity -ne $Affinity) { $p.ProcessorAffinity = $Affinity } } catch {}
}
function Start-Client {
    $id = [AsxHide]::Start($GameHost, "run `"$GameExe`" --execute -- -skipToIIS", $Stage)
    # Out-Null: Write-Run also writes to the pipeline, which would make this return an array.
    Write-Run "client pid $id on desktop $([AsxHide]::DesktopName)" | Out-Null
    [void]$started.Add($id)
    Set-Light $id
    return $id
}
# Stops a process tree this script started and waits until every one of those processes is gone.
function Stop-Tree([int]$id) {
    $tree = Get-Tree $id
    & taskkill.exe /PID $id /T /F 2>&1 | Out-Null
    foreach ($p in $tree) { Stop-Process -Id $p -Force -ErrorAction SilentlyContinue }
    $until = (Get-Date).AddSeconds(15)
    while ((Get-Date) -lt $until -and ($tree | Where-Object { Get-Process -Id $_ -ErrorAction SilentlyContinue })) { Start-Sleep -Milliseconds 250 }
}

$client = Start-Client
$clientStart = Get-Date
$strikes = 0; $tick = 0; $tree = $null; $everMuted = $false; $muteFailed = $false
$nextAlive = (Get-Date).AddSeconds(15); $lastLen = -1; $restarted = $false
$seen = @{}; $end = (Get-Date).AddMinutes($Minutes); $lastMute = ''
while ((Get-Date) -lt $end) {
    if (-not (Get-Process -Id $client -ErrorAction SilentlyContinue)) { Write-Run 'client exited'; break }
    $tick++
    if ((Get-Date) -gt $nextAlive) {
        # Server heartbeat every 15 s: CPU time, threads and when it last printed anything.
        $nextAlive = (Get-Date).AddSeconds(15); $sp = Get-Process -Id $srv.Id -ErrorAction SilentlyContinue
        $lastOut = (Get-Item "$out\server.out.log").LastWriteTimeUtc.ToString('HH:mm:ss')
        if ($sp) { "$((Get-Date).ToUniversalTime().ToString('HH:mm:ss')) alive cpu=$([int]$sp.TotalProcessorTime.TotalSeconds)s threads=$($sp.Threads.Count) last_output=$lastOut" | Out-File -Append "$out\alive.log" }
        else { Write-Run "SERVER EXITED code=$($srv.ExitCode) last_output=$lastOut" }
        foreach ($g in (Get-Tree $client)) { Set-Light $g }
    }
    if ($null -eq $tree -or ($tick % 50) -eq 0) { $tree = Get-Tree $client }
    foreach ($h in [AsxHide]::Windows($tree)) {
        $d = [AsxHide]::Describe($h)
        if ((-not [AsxHide]::IsOffScreen($h) -and -not ($d -match 'iconic=True')) -or ($d -match 'foreground=True')) { $strikes++; Write-Run "visible or focused (strike $strikes): $d" }
        [AsxHide]::NoActivate($h)
        if (-not [AsxHide]::IsOffScreen($h)) { [AsxHide]::OffScreen($h) }
    }
    if ($strikes -ge 2) { Write-Run 'ABORT: the game window would not stay hidden'; break }
    $m = try { [AsxHide]::Mute($tree) } catch { "error $($_.Exception.Message)" }
    if ($m -ne $lastMute) { Write-Run "muted sessions $m"; $lastMute = $m }
    if ($m -match '^([1-9]\d*)/\1$') { $everMuted = $true }
    # A game that cannot be confirmed muted within 2 minutes stops the run.
    if (-not $everMuted -and ((Get-Date) - $clientStart).TotalSeconds -gt 120) { Write-Run 'ABORT: the game could not be confirmed muted within 2 minutes'; $muteFailed = $true; break }

    # Log every check line once; a SCREEN line asks the client for a capture.
    $len = (Get-Item "$out\server.out.log").Length
    if ($len -ne $lastLen) {
        $lastLen = $len
        foreach ($l in (Select-String -Path "$out\server.out.log" -Pattern '\[asx-livecheck\]')) {
            $t = $l.Line -replace '\x1b\[[0-9;]*m', ''
            if ($seen.ContainsKey($t)) { continue }
            $seen[$t] = $true
            Write-Run ($t -replace '^.*\[asx-livecheck\] ', '')
            if ($t -match 'SCREEN ([a-z-]+)') { Set-Content -Path "$Stage\cap\capture.req" -Value $Matches[1] -NoNewline }
            if ($t -match 'DONE phase=2') { $end = (Get-Date).AddSeconds(8) }
            if ($t -match 'DONE phase=1' -and -not $restarted) {
                # Reconnect: stop the client, start it again, let phase 2 compare what was saved.
                $restarted = $true
                Start-Sleep 8
                Write-Run 'restarting the client for the reconnect check'
                Stop-Tree $client
                Start-Sleep 12
                $client = Start-Client; $clientStart = Get-Date; $tree = $null; $tick = 0; $strikes = 0; $everMuted = $false
                $end = (Get-Date).AddMinutes(8)
                break
            }
        }
    }
    if ($tick -lt 1500) { Start-Sleep -Milliseconds 40 } else { Start-Sleep -Milliseconds 250 }
}
Write-Run 'stopping my processes'
Stop-Tree $client
Stop-Tree $srv.Id
# Every process this script started, including the first client of the reconnect check.
$left = @(@($started) + $srv.Id | Sort-Object -Unique | Where-Object { Get-Process -Id $_ -ErrorAction SilentlyContinue })
foreach ($p in $left) { Stop-Process -Id $p -Force -ErrorAction SilentlyContinue }
if ($left.Count) { Start-Sleep 3; $left = @($left | Where-Object { Get-Process -Id $_ -ErrorAction SilentlyContinue }) }
Write-Run "left running: $($left.Count) $($left -join ',')"
if ($muteFailed) { Write-Run 'RESULT: aborted, the game was not confirmed muted'; exit 2 }
Get-ChildItem "$Stage\cap\*.bmp" -ErrorAction SilentlyContinue | Move-Item -Destination $out
Write-Run "output $out"
