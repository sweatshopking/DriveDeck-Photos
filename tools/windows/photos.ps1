# Starts Photos to try it, or to look at it, with settings, library and cache of its own: nothing of yours is used but the folder
# that's named. Only Photos' own window is ever in a picture.
#   photos.ps1 -Folder C:\some\copies                      starts it and leaves it open
#   photos.ps1 -Folder C:\some\copies -Out a.png           takes a picture of the window after -Wait seconds, and closes it
#   ... -Do "click,640,280;wait,3000;shot,photo"           clicks there, waits so many ms, and takes another one: a-photo.png
param([string]$Folder, [string]$Out, [int]$Wait = 8, [string]$Do = '', [string]$Box, [string]$Exe)
$root = Resolve-Path "$PSScriptRoot\..\.."
$tools = if ($env:DDP_TOOLS) { $env:DDP_TOOLS } else { Join-Path (Split-Path $root) 'DriveDeck-tools' }
if (-not $Box) { $Box = Join-Path $tools 'box' }
# (whole paths: Photos doesn't take others for its folders, and would use your own settings)
$Box = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($Box)
if ($Out) { $Out = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($Out) }
foreach ($d in 'config\drivedeck-photos', 'data', 'cache') { New-Item -ItemType Directory -Force (Join-Path $Box $d) | Out-Null }
if (-not $Exe) {
  # (a copy: a program that runs can't be built again)
  $Exe = Join-Path $Box 'photos.exe'; $new = Join-Path $root 'target\debug\drivedeck-photos.exe'
  try { Copy-Item -LiteralPath $new $Exe -Force -ErrorAction Stop } catch { "(the one from before is used: $($_.Exception.Message))" }
  # (and the libraries for HEIC, videos and RAW beside it, as in the package)
  $libs = Join-Path $tools 'windows-libs-x86_64\lib'
  if (Test-Path $libs) { New-Item -ItemType Directory -Force (Join-Path $Box 'lib') | Out-Null; Copy-Item "$libs\*" (Join-Path $Box 'lib') -Force -ErrorAction SilentlyContinue }
}
if ($Folder) {
  $json = @{ folders = @((Resolve-Path -LiteralPath $Folder).Path); no_updates = $true } | ConvertTo-Json
  [IO.File]::WriteAllText((Join-Path $Box 'config\drivedeck-photos\settings.json'), $json)
}
$s = New-Object Diagnostics.ProcessStartInfo $Exe; $s.UseShellExecute = $false; $s.CreateNoWindow = $true
foreach ($d in 'config', 'data', 'cache') { $s.EnvironmentVariables["XDG_$($d.ToUpper())_HOME"] = Join-Path $Box $d }
$p = [Diagnostics.Process]::Start($s)
if (-not $Out) { Start-Sleep 4; if ($p.HasExited) { "it ended by itself: $($p.ExitCode)"; exit 1 }; "Photos is running (process $($p.Id))"; exit 0 }
Add-Type -AssemblyName System.Drawing
Add-Type @'
using System; using System.Runtime.InteropServices;
public static class W {
  [DllImport("user32.dll")] public static extern bool GetClientRect(IntPtr h, out R r);
  [DllImport("user32.dll")] public static extern bool PrintWindow(IntPtr h, IntPtr dc, uint f);
  [DllImport("user32.dll")] public static extern bool PostMessage(IntPtr h, uint m, IntPtr w, IntPtr l);
  [DllImport("user32.dll")] public static extern bool SetProcessDPIAware();
  public delegate bool E(IntPtr h, IntPtr l);
  [DllImport("user32.dll")] public static extern bool EnumWindows(E f, IntPtr l);
  [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr h, out uint p);
  [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr h);
  public static IntPtr Of(int pid) { IntPtr best = IntPtr.Zero; int most = 0; EnumWindows((h, l) => { uint p; GetWindowThreadProcessId(h, out p); R r; if (p == pid && IsWindowVisible(h) && GetClientRect(h, out r) && r.Rr * r.B > most) { most = r.Rr * r.B; best = h; } return true; }, IntPtr.Zero); return best; }
  public struct R { public int L, T, Rr, B; }
}
'@
[void][W]::SetProcessDPIAware()
for ($i = 0; $i -lt 60; $i++) { Start-Sleep -Milliseconds 500; if ($p.HasExited -or [W]::Of($p.Id) -ne [IntPtr]::Zero) { break } }
if ($p.HasExited) { "it ended by itself: $($p.ExitCode)"; exit 1 }
Start-Sleep -Seconds $Wait
$win = [W]::Of($p.Id)
function Shot($to) { $r = New-Object W+R; [void][W]::GetClientRect($win, [ref]$r); $b = New-Object Drawing.Bitmap $r.Rr, $r.B; $g = [Drawing.Graphics]::FromImage($b); $dc = $g.GetHdc(); [void][W]::PrintWindow($win, $dc, 3); $g.ReleaseHdc($dc); $g.Dispose(); $b.Save($to); "$to $($r.Rr)x$($r.B)"; $b.Dispose() }
Shot $Out
foreach ($d in $Do.Split(';')) {
  $a = $d.Split(',')
  if ($a[0] -eq 'click') {
    # (slowly: a click that comes before the window has drawn what's under it does something else)
    $l = [IntPtr](([int]$a[2] -shl 16) -bor [int]$a[1])
    foreach ($m in @(0x200, 0, 350), @(0x200, 0, 200), @(0x201, 1, 120), @(0x202, 0, 0)) { [void][W]::PostMessage($win, $m[0], [IntPtr]$m[1], $l); Start-Sleep -Milliseconds $m[2] }
  }
  if ($a[0] -eq 'wait') { Start-Sleep -Milliseconds ([int]$a[1]) }
  if ($a[0] -eq 'shot') { Shot ($Out -replace '\.png$', "-$($a[1]).png") }
}
$p.Refresh(); 'memory: {0:n0} MB' -f ($p.WorkingSet64 / 1MB)
[void][W]::PostMessage($win, 0x10, [IntPtr]0, [IntPtr]0)
if (-not $p.WaitForExit(8000)) { 'it did not close by itself'; $p.Kill() }
