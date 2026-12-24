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

$csc = "C:\Windows\Microsoft.NET\Framework64\v4.0.30319\csc.exe"
$src = 'using System.Windows.Forms; class P { [System.STAThread] static void Main(string[] a) { var f = new Form { Text = "ctl", Width = 600, Height = 300 }; if (IC) f.Icon = System.Drawing.Icon.ExtractAssociatedIcon(Application.ExecutablePath); Application.Run(f); } }'
mkdir C:\ctl | Out-Null
$git = (Get-ChildItem "C:\Program Files\Git" -Recurse -Filter git-for-windows.ico | Select-Object -First 1).FullName; "git ico: $git"
foreach ($c in @(@("ctlnomus", "$pwd\assets\brand\icons\nomus.ico", "true"), @("ctlgit", $git, "true"), @("ctlgitnowin", $git, "false"))) {
  $src.Replace("IC)", $c[2] + ")") | Set-Content C:\ctl\s.cs
  & $csc /nologo /target:winexe "/win32icon:$($c[1])" "/out:C:\ctl\$($c[0]).exe" C:\ctl\s.cs
  Probe $c[0] "C:\ctl\$($c[0]).exe"
}
mkdir C:\other | Out-Null; Copy-Item "$dir\nomus.exe" C:\other\nomus2.exe
Probe "copy" "C:\other\nomus2.exe"
Shot "5-desktop"
