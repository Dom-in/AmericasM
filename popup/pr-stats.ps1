# Writes stats.json next to this script every 5 minutes: Dom-in's pull requests to Vonsek/AmericasM
# by state. Read by board.ps1.
$out = Join-Path $PSScriptRoot 'stats.json'
while ($true) {
  try {
    $prs = gh pr list --repo Vonsek/AmericasM --author Dom-in --state all --limit 500 --json state | ConvertFrom-Json
    $s = [ordered]@{
      open   = @($prs | Where-Object state -eq 'OPEN').Count
      merged = @($prs | Where-Object state -eq 'MERGED').Count
      closed = @($prs | Where-Object state -eq 'CLOSED').Count
      at     = (Get-Date).ToString('HH:mm')
    }
    $s | ConvertTo-Json | Set-Content (Join-Path $PSScriptRoot 'stats.tmp') -Encoding UTF8
    Move-Item -Force (Join-Path $PSScriptRoot 'stats.tmp') $out
  } catch {}
  Start-Sleep -Seconds 300
}
