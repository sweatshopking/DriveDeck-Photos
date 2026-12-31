# Photos on Windows with a real Nextcloud server: a throwaway one on a Linux PC, with made-up people and photos. There, first:
#   tools/nextcloud-server.sh up [33|34|35]
# Then here, with how that PC is reached by ssh (a key has to be set up: nothing is typed) and where the project is on it:
#   nextcloud-tests.ps1 -Server me@linux-pc -Project /where/it/is [-Only all_of_it] [-Before 'export SOMETHING=…;']
# The tests only take a server at 127.0.0.1: ssh brings it here for as long as they run. Nothing of yours is used.
param([Parameter(Mandatory)][string]$Server, [Parameter(Mandatory)][string]$Project, [string]$Only, [string]$Before = '')
$ErrorActionPreference = 'Stop'
$root = (Resolve-Path "$PSScriptRoot\..\..").Path; $Box = Join-Path $root '.testlib-nextcloud'
if (Test-Path -LiteralPath $Box) { Remove-Item -LiteralPath $Box -Recurse -Force }
New-Item -ItemType Directory -Force "$Box\config\drivedeck\nextcloud\test" | Out-Null
$from = "$Server`:$Project/.testlib-nextcloud"
foreach ($f in @('config/drivedeck/nextcloud/test/account.json', 'config\drivedeck\nextcloud\test\account.json'), @('dated.jpg', 'dated.jpg'), @('clip.mp4', 'clip.mp4')) {
  & scp -q -o BatchMode=yes "$from/$($f[0])" (Join-Path $Box $f[1]); if ($LASTEXITCODE) { throw "couldn't get $($f[0]): is the server up there?" }
}
$line = Start-Process ssh -ArgumentList '-o', 'BatchMode=yes', '-o', 'ExitOnForwardFailure=yes', '-N', '-L', '8095:127.0.0.1:8095', $Server -PassThru -WindowStyle Hidden
$bad = 0
try {
  for ($i = 0; $i -lt 40; $i++) { Start-Sleep -Milliseconds 250; if ($line.HasExited) { throw 'the line to the server broke off (is port 8095 taken here?)' }; if ((& curl.exe -s --noproxy '*' http://127.0.0.1:8095/status.php) -match '"installed":true') { break } }
  $env:DDP_OCC = "ssh -o BatchMode=yes $Server $Before podman exec -u www-data ddp-nextcloud php occ"
  $env:NO_PROXY = '*'; $env:no_proxy = '*'; $env:XDG_CONFIG_HOME = "$Box\config"; $env:DDP_DATED = "$Box\dated.jpg"; $env:DDP_CLIP = "$Box\clip.mp4"; $env:DDP_OTHER = 'kate:made-up-kate-1'
  # (what the server can't draw, Photos does: with the libraries it brings along)
  $libs = Join-Path ($(if ($env:DDP_TOOLS) { $env:DDP_TOOLS } else { Join-Path (Split-Path $root) 'DriveDeck-tools' })) 'windows-libs-x86_64\lib'
  if (Test-Path $libs) { $env:DDP_LIBS = $libs }
  $tests = 'all_of_it', 'in_two_places', 'on_a_drive_that_isnt_there', 'others_and_trouble', 'shared_twice', 'changed_and_shared', 'of_one_name', 'what_it_cant_draw', 'how_long'
  # (each looks at a library of its own: one after the other, in processes of their own)
  foreach ($t in $tests) {
    if ($Only -and $t -ne $Only) { continue }
    $env:XDG_DATA_HOME = "$Box\$t\data"; $env:XDG_CACHE_HOME = "$Box\$t\cache"
    Push-Location $root; try { & cargo test -q --locked --test nextcloud -- --ignored --nocapture $t } finally { Pop-Location }
    if ($LASTEXITCODE) { $bad++; "went wrong: $t" } else { "fine: $t" }
  }
} finally { if (-not $line.HasExited) { Stop-Process -Id $line.Id -Confirm:$false } }
if ($bad) { "$bad went wrong"; exit 1 }
