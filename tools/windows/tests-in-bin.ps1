# Lists what Photos' tests left in the Recycle Bin (only files that were in the tests' own temporary folders); -Remove takes those away
param([switch]$Remove)
$sid = [Security.Principal.WindowsIdentity]::GetCurrent().User.Value; $bin = "C:\`$Recycle.Bin\$sid"
$temp = [IO.Path]::GetTempPath().TrimEnd('\'); $mine = 0; $other = 0; $dirs = @{}
foreach ($i in Get-ChildItem -LiteralPath $bin -Force -Filter '$I*' -File -ErrorAction SilentlyContinue) {
  $b = [IO.File]::ReadAllBytes($i.FullName); if ($b.Length -lt 30 -or $b[0] -ne 2) { $other++; continue }
  $n = [BitConverter]::ToInt32($b, 24); $p = [Text.Encoding]::Unicode.GetString($b, 28, [Math]::Min($n * 2, $b.Length - 28)).TrimEnd([char]0)
  $rest = if ($p.StartsWith("$temp\", 'OrdinalIgnoreCase')) { $p.Substring($temp.Length + 1).Split('\')[0] } else { '' }
  if ($rest -match '^(ddp-(files|changes|od|sources|add)-[\w-]+|\.tmp\w{6})$') { $mine++; $dirs[($rest -replace '\d+$|\w{6}$', '*')]++
    if ($Remove) { $r = Join-Path $bin ('$R' + $i.Name.Substring(2)); if (Test-Path -LiteralPath $r -PathType Leaf) { Remove-Item -LiteralPath $r -Force }; Remove-Item -LiteralPath $i.FullName -Force } } else { $other++ } }
"from the tests: $mine"; $dirs.GetEnumerator() | ForEach-Object { "  $($_.Key): $($_.Value)" }; "anything else (left alone): $other"
