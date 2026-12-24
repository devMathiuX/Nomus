mkdir out | Out-Null
Add-Type -AssemblyName System.Drawing, System.Windows.Forms
Add-Type @"
using System; using System.Runtime.InteropServices;
public struct RECT { public int L, T, R, B; }
public static class U {
  [DllImport("user32.dll")] public static extern bool SetProcessDPIAware();
  [DllImport("user32.dll")] public static extern bool SetCursorPos(int x, int y);
  [DllImport("user32.dll")] public static extern void mouse_event(uint f, uint x, uint y, uint d, UIntPtr e);
  [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h, out RECT r);
  [DllImport("user32.dll")] public static extern bool IsZoomed(IntPtr h);
  [DllImport("user32.dll")] public static extern bool IsIconic(IntPtr h);
  [DllImport("user32.dll")] public static extern bool ShowWindow(IntPtr h, int c);
  [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr h);
  [DllImport("user32.dll")] public static extern IntPtr SendMessage(IntPtr h, uint m, IntPtr w, IntPtr l);
}
"@
[U]::SetProcessDPIAware() | Out-Null
Set-DisplayResolution -Width 1920 -Height 1080 -Force
$iscc = (Get-Command iscc -ErrorAction SilentlyContinue).Source
if (-not $iscc) { $iscc = "C:\Program Files (x86)\Inno Setup 6\ISCC.exe" }
if (-not (Test-Path $iscc)) { choco install innosetup -y --no-progress | Out-Null }
& $iscc /Q /DAppVersion=0.4.1 /DNumericVersion=0.4.1 packaging\windows\nomus.iss
if ($LASTEXITCODE) { throw "iscc failed" }
Start-Process -Wait (Get-ChildItem dist\*setup.exe).FullName "/VERYSILENT /TASKS=desktopicon,associate"
$dir = "$env:LOCALAPPDATA\Programs\Nomus"; Get-ChildItem $dir | Format-Table Name, Length
$sh = New-Object -ComObject WScript.Shell
Get-ChildItem ([Environment]::GetFolderPath("Desktop")), "$env:APPDATA\Microsoft\Windows\Start Menu\Programs" -Recurse -Filter Nomus.lnk |
  % { "$($_.FullName) icon: $($sh.CreateShortcut($_.FullName).IconLocation)" }
[System.Drawing.Icon]::ExtractAssociatedIcon("$dir\nomus.exe").ToBitmap().Save("$pwd\out\exe-icon.png")
(Get-Item "$dir\nomus.exe").VersionInfo | Format-List ProductName, FileDescription, FileVersion

function Shot($n) {
  $b = [System.Windows.Forms.SystemInformation]::VirtualScreen
  $i = New-Object System.Drawing.Bitmap $b.Width, $b.Height
  $g = [System.Drawing.Graphics]::FromImage($i); $g.CopyFromScreen(0, 0, 0, 0, $i.Size); $i.Save("$pwd\out\$n.png")
}
$p = Start-Process "$dir\nomus.exe" -PassThru -RedirectStandardError out\err.txt -RedirectStandardOutput out\log.txt
Start-Sleep 15; $p.Refresh(); $h = $p.MainWindowHandle
function Rect { $r = New-Object RECT; [U]::GetWindowRect($h, [ref]$r) | Out-Null; $r }
function Say($n) { Start-Sleep -m 1200; $r = Rect; "{0}: {1},{2} {3}x{4} max={5} min={6}" -f $n, $r.L, $r.T, ($r.R - $r.L), ($r.B - $r.T), [U]::IsZoomed($h), [U]::IsIconic($h) }
function Btn($f) { [U]::mouse_event($f, 0, 0, 0, [UIntPtr]::Zero) }
function Click([int]$x, [int]$y) { [U]::SetCursorPos($x, $y) | Out-Null; Start-Sleep -m 400; Btn 2; Start-Sleep -m 60; Btn 4 }
function Drag([int]$x, [int]$y, [int]$dx, [int]$dy) {
  [U]::SetCursorPos($x, $y) | Out-Null; Start-Sleep -m 500; Btn 2; Start-Sleep -m 150
  1..10 | % { [U]::SetCursorPos([int]($x + $dx * $_ / 10), [int]($y + $dy * $_ / 10)) | Out-Null; Start-Sleep -m 200 }
  Btn 4
}
"screen: $([System.Windows.Forms.SystemInformation]::VirtualScreen)  title: $($p.MainWindowTitle)"
"window icons: big=$([U]::SendMessage($h, 0x7F, [IntPtr]1, [IntPtr]0)) small=$([U]::SendMessage($h, 0x7F, [IntPtr]0, [IntPtr]0))"
[U]::SetForegroundWindow($h) | Out-Null; Say "start"; Shot "1-start"
$r = Rect; Drag ($r.L + 850) ($r.T + 22) 200 150; Say "bar drag 200,150"
$r = Rect; Drag ($r.L + 3) ($r.T + 300) 80 0; Say "left edge +80"
$r = Rect; Drag ($r.R - 3) ($r.T + 3) -60 30; Say "NE corner -60,+30"
$r = Rect; Drag ($r.L + 400) ($r.B - 3) 0 -50; Say "bottom edge -50"
Shot "2-resized"
$r = Rect; Click ($r.R - 69) ($r.T + 22); Say "maximize"; $r = Rect; [U]::SetCursorPos($r.R - 25, 22) | Out-Null; Start-Sleep 1; Shot "3-maximized"
Click (1920 - 69) 20; Say "restore"
$r = Rect; Click ($r.L + 640) ($r.T + 22); Start-Sleep -m 40; Btn 2; Btn 4; Say "double click"
[U]::ShowWindow($h, 9) | Out-Null; Say "restored"
$r = Rect; Click ($r.R - 115) ($r.T + 22); Say "minimize"; Shot "4-taskbar"
[U]::ShowWindow($h, 9) | Out-Null; Say "back"
$r = Rect; Click ($r.R - 23) ($r.T + 22); Start-Sleep 3; "closed: $($p.HasExited)"
Get-Content out\err.txt, out\log.txt | Select-Object -Last 15

function BarShot($n) {
  $i = New-Object System.Drawing.Bitmap 900, 60
  $g = [System.Drawing.Graphics]::FromImage($i); $g.CopyFromScreen(500, 1020, 0, 0, $i.Size); $i.Save("$pwd\out\bar-$n.png")
}
function Probe($n, $exe) {
  $q = Start-Process $exe -PassThru; Start-Sleep 10; $q.Refresh(); $w = $q.MainWindowHandle
  foreach ($k in 0, 1, 2) {
    $ic = [U]::SendMessage($w, 0x7F, [IntPtr]$k, [IntPtr]0)
    "$n icon $k = $ic"
    if ($ic -ne 0) { try { [System.Drawing.Icon]::FromHandle($ic).ToBitmap().Save("$pwd\out\hicon-$n-$k.png") } catch { "  bad: $_" } }
  }
  BarShot $n; $q.CloseMainWindow() | Out-Null; Start-Sleep 2; if (!$q.HasExited) { $q.Kill() }
}
Probe "installed" "$dir\nomus.exe"
mkdir C:\other | Out-Null; Copy-Item "$dir\nomus.exe" C:\other\nomus2.exe
Probe "copy" "C:\other\nomus2.exe"
Invoke-WebRequest https://github.com/devMathiuX/Nomus/releases/download/v0.4.0/nomus-0.4.0-windows-x86_64.zip -OutFile old.zip
Expand-Archive old.zip C:\old; $old = (Get-ChildItem C:\old -Recurse -Filter nomus.exe)[0].FullName
Probe "old" $old
Stop-Process -Name explorer -Force; Start-Sleep 12
Probe "installed-after-explorer" "$dir\nomus.exe"
Probe "copy-after-explorer" "C:\other\nomus2.exe"
Shot "5-desktop"
