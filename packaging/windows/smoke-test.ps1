# Installs the finished installer the way somebody would, checks that what it needs came along, opens the window with made-up photos
# and takes a picture of it, and takes Photos away again. For a throwaway machine (GitHub's); on your own PC it uses your settings.
#   smoke-test.ps1 -Setup dist\DriveDeck-Photos-…-setup.exe [-Out dist\smoke.png]
param([Parameter(Mandatory)][string]$Setup, [string]$Out = 'smoke-windows.png')
$ErrorActionPreference = 'Stop'
function Fail($why) { Write-Output "::error::$why"; exit 1 }
$Setup = (Resolve-Path -LiteralPath $Setup).Path; $Out = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($Out)
"This PC: $((Get-CimInstance Win32_OperatingSystem).Caption), $((Get-CimInstance Win32_Processor | Select-Object -First 1).Name)"
"Microsoft's C++ runtime is here: $(Test-Path "$env:SystemRoot\System32\vcruntime140.dll") (Photos doesn't need it)"
$dir = Join-Path $env:LOCALAPPDATA 'Programs\DriveDeck Photos'; $exe = Join-Path $dir 'drivedeck-photos.exe'
$p = Start-Process $Setup -ArgumentList '/S' -PassThru -Wait; if ($p.ExitCode -or -not (Test-Path $exe)) { Fail "it didn't install: $($p.ExitCode)" }
"installed: $([math]::Round((Get-ChildItem $dir -Recurse -File | Measure-Object Length -Sum).Sum / 1MB)) MB"
# (a program with a window: its answer only comes into a file; for HEIC it needs a part of Windows' own besides, which doesn't come along)
$to = Join-Path $env:TEMP 'ddp-check.txt'; Start-Process $exe -ArgumentList '--check' -Wait -RedirectStandardOutput $to; $said = Get-Content $to; $said; if (@($said -match ': (yes|not yet, Windows lacks its HEVC Video Extensions)$').Count -ne 4) { Fail "something it needs didn't come along" }

# made-up photos, from nothing but Windows' own means
Add-Type -AssemblyName System.Drawing
$photos = Join-Path $env:TEMP 'ddp-smoke-photos'; New-Item -ItemType Directory -Force $photos | Out-Null
foreach ($n in 1..6) {
  $b = New-Object Drawing.Bitmap 900, 600; $g = [Drawing.Graphics]::FromImage($b)
  $g.Clear([Drawing.Color]::FromArgb(40 * $n, 200 - 25 * $n, 90)); $g.FillEllipse([Drawing.Brushes]::White, 100 * $n, 150, 200, 200); $g.Dispose()
  $b.Save((Join-Path $photos "Foto $n.jpg"), [Drawing.Imaging.ImageFormat]::Jpeg); $b.Dispose()
}
& "$PSScriptRoot\..\..\tools\windows\photos.ps1" -Folder $photos -Exe $exe -Box (Join-Path $env:TEMP 'ddp-smoke') -Out $Out -Wait 20
if (-not (Test-Path $Out)) { Fail 'no window' }
$b = New-Object Drawing.Bitmap $Out; $seen = @{}; for ($x = 5; $x -lt $b.Width; $x += 9) { for ($y = 5; $y -lt $b.Height; $y += 9) { $seen[$b.GetPixel($x, $y).ToArgb()] = 1 } }; $b.Dispose()
"colours in the window: $($seen.Count)"; if ($seen.Count -lt 20) { Fail 'the window is empty' }

$p = Start-Process (Join-Path $dir 'uninstall.exe') -ArgumentList '/S' -PassThru -Wait; Start-Sleep 5
if (Test-Path $dir) { Fail "it left something: $((Get-ChildItem $dir -Recurse).Name -join ', ')" }
'installed, checked, opened and taken away again'
