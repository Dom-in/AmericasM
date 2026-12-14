# Always-on-top AmericasM work board (one per PC). Shows board.json (next to this script), refreshed every 2 s.
# Never takes focus, so the game keeps running. Drag it with the left mouse button; right-click to close.
Add-Type -AssemblyName System.Windows.Forms, System.Drawing
Add-Type @"
using System; using System.Windows.Forms;
public class NoActivateForm : Form {
  protected override bool ShowWithoutActivation { get { return true; } }
  protected override CreateParams CreateParams { get {
    var cp = base.CreateParams; cp.ExStyle |= 0x08000000 | 0x00000008 | 0x00000080; return cp; } } // NOACTIVATE | TOPMOST | TOOLWINDOW
  protected override void WndProc(ref Message m) {
    if (m.Msg == 0x0021) { m.Result = (IntPtr)3; return; } // WM_MOUSEACTIVATE -> MA_NOACTIVATE
    base.WndProc(ref m);
  }
}
"@ -ReferencedAssemblies System.Windows.Forms
$json = Join-Path $PSScriptRoot 'board.json'
$f = New-Object NoActivateForm
$f.FormBorderStyle = 'None'; $f.TopMost = $true; $f.StartPosition = 'Manual'
$f.BackColor = [Drawing.Color]::FromArgb(18,18,18); $f.Opacity = 0.9
$f.Width = 360; $f.Height = 300
$wa = [Windows.Forms.Screen]::PrimaryScreen.WorkingArea
$f.Location = New-Object Drawing.Point(($wa.Right - $f.Width - 12), ($wa.Top + 12))
$box = New-Object Windows.Forms.Label
$box.Dock = 'Fill'; $box.ForeColor = [Drawing.Color]::White; $box.Padding = New-Object Windows.Forms.Padding(10)
$box.Font = New-Object Drawing.Font('Segoe UI', 9)
$f.Controls.Add($box)
$drag = $null
$box.Add_MouseDown({ param($s,$e) if ($e.Button -eq 'Right') { $f.Close() } else { $script:drag = $e.Location } })
$box.Add_MouseMove({ param($s,$e) if ($script:drag) { $f.Left += $e.X - $script:drag.X; $f.Top += $e.Y - $script:drag.Y } })
$box.Add_MouseUp({ $script:drag = $null })
function Update-Board {
  try {
    $b = Get-Content $json -Raw -Encoding UTF8 | ConvertFrom-Json
    $t = "AMERICASM - IN PROGRESS`n"
    foreach ($i in $b.progress) { $t += "> $($i.title)`n    $($i.detail)`n" }
    if (-not $b.progress) { $t += "(nothing)`n" }
    $t += "`nTO DO`n"
    foreach ($i in $b.todo) { $t += "- $($i.title)`n" }
    $st = Join-Path $PSScriptRoot 'stats.json'
    if (Test-Path $st) {
      $s = Get-Content $st -Raw -Encoding UTF8 | ConvertFrom-Json
      $t = "PRs: $($s.open) open  |  $($s.merged) merged  |  $($s.closed) closed   ($($s.at))`n`n" + $t
    }
    $box.Text = $t
    $f.Height = [Math]::Min(700, [Windows.Forms.TextRenderer]::MeasureText($t, $box.Font, (New-Object Drawing.Size(340, 2000)), 'WordBreak').Height + 30)
  } catch { $box.Text = "board.json unreadable: $_" }
}
$timer = New-Object Windows.Forms.Timer; $timer.Interval = 2000
Add-Type -Namespace B -Name W -MemberDefinition '[DllImport("user32.dll")] public static extern bool SetWindowPos(IntPtr h, IntPtr a, int x, int y, int cx, int cy, uint f);'
# HWND_TOPMOST, SWP_NOMOVE|SWP_NOSIZE|SWP_NOACTIVATE|SWP_SHOWWINDOW: back on top even after a game took the top.
$timer.Add_Tick({ Update-Board; [void][B.W]::SetWindowPos($f.Handle, [IntPtr](-1), 0, 0, 0, 0, 0x53) })
Update-Board; $timer.Start()
[Windows.Forms.Application]::Run($f)
