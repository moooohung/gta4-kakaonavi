$ErrorActionPreference = 'Stop'
$tools = $PSScriptRoot
$helper = Join-Path $tools 'PqpNavi-collect.ps1'
$bat = Join-Path $tools 'PqpNavi-test.bat'
$stops = Join-Path $tools 'PqpNavi-pipeline-stops.ini'
$root = Join-Path $env:TEMP ('pqpnavi-collect-selftest-' + [guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Force $root | Out-Null

function New-FakeConnector {
    param([string]$Path, [uint16]$Machine = 0x8664, [bool]$Marker = $true)
    $markerBytes = @()
    if ($Marker) { $markerBytes = [Text.Encoding]::ASCII.GetBytes('PIPELINE SWEEP complete:') }
    $bytes = [byte[]]::new(70 + $markerBytes.Count)
    $bytes[0] = 0x4D; $bytes[1] = 0x5A
    [BitConverter]::GetBytes([int]64).CopyTo($bytes, 0x3C)
    $bytes[64] = 0x50; $bytes[65] = 0x45
    [BitConverter]::GetBytes($Machine).CopyTo($bytes, 68)
    if ($markerBytes.Count) { $markerBytes.CopyTo($bytes, 70) }
    [IO.File]::WriteAllBytes($Path, $bytes)
}

function New-Game {
    param([string]$Name)
    $game = Join-Path $root $Name
    $local = Join-Path $root ($Name + '-local')
    New-Item -ItemType Directory -Force $game, $local, (Join-Path $game '_pqpnavi-test') | Out-Null
    Set-Content -LiteralPath (Join-Path $game 'game_scarlett_master.exe') -Value 'title'
    Set-Content -LiteralPath (Join-Path $game 'libHttpClient.GDK.orig.dll') -Value 'original'
    Set-Content -LiteralPath (Join-Path $game 'PqpNavi6.dll') -Value 'installed'
    New-FakeConnector (Join-Path $game '_pqpnavi-test/xinput1_4.dll')
    Set-Content -LiteralPath (Join-Path $game '_pqpnavi-test/PqpNavi.ini') -Value 'settings'
    return @{ Game = $game; Local = $local }
}

$connector = Join-Path $root 'connector.dll'
New-FakeConnector $connector
$null = & pwsh -NoProfile -NonInteractive -File $helper dll -Path $connector
if ($LASTEXITCODE -ne 0) { throw 'valid connector was rejected' }
New-FakeConnector $connector 0x14C $true
$null = & pwsh -NoProfile -NonInteractive -File $helper dll -Path $connector 2>&1
if ($LASTEXITCODE -eq 0) { throw 'x86 connector was accepted' }
New-FakeConnector $connector 0x8664 $false
$null = & pwsh -NoProfile -NonInteractive -File $helper dll -Path $connector 2>&1
if ($LASTEXITCODE -eq 0) { throw 'connector without the sweep marker was accepted' }
'connector_guard=passed'

$env:LOCALAPPDATA = Join-Path $root 'cache-local'
New-Item -ItemType Directory -Force (Join-Path $env:LOCALAPPDATA 'foxhound') | Out-Null
$prepared = Join-Path $env:LOCALAPPDATA 'foxhound/prepared.txt'
$launcherIni = Join-Path $env:LOCALAPPDATA 'foxhound/launcher.ini'
Set-Content -LiteralPath $prepared -Value 'VICTORY_CACHE_DIR="C:\Prepared Cache\foxhound"'
$env:VICTORY_CACHE_DIR = 'C:\Env Cache\foxhound'
Set-Content -LiteralPath $launcherIni -Value 'cache=C:\\Escaped Cache\\foxhound'
$resolved = & pwsh -NoProfile -NonInteractive -File $helper foxhound-cache
if ($LASTEXITCODE -ne 0 -or $resolved -ne 'C:\Escaped Cache\foxhound') { throw "escaped launcher cache resolution failed: $resolved" }
Remove-Item -LiteralPath $launcherIni
$resolved = & pwsh -NoProfile -NonInteractive -File $helper foxhound-cache
if ($resolved -ne (Join-Path $env:LOCALAPPDATA 'victory\cache')) { throw 'default cache resolution used inherited or prepared history' }
Remove-Item Env:VICTORY_CACHE_DIR
Remove-Item -LiteralPath $prepared
'foxhound_cache=passed'

$fixture = New-Game 'collect'
New-Item -ItemType Directory -Force (Join-Path $fixture.Game 'mandy/scripts'), (Join-Path $fixture.Game 'mandy/d3d12/target/diag') | Out-Null
$hostDir = Join-Path $fixture.Game 'mandy/d3d12/target/diag'
$launcher = Join-Path $fixture.Game 'mandy/scripts/play-d3d12.ps1'
Set-Content -LiteralPath (Join-Path $hostDir 'PqpNavi.log') -Value 'old-log'
$pass = @'
param([string]$Game, [string]$Data, [int]$Resolution, [switch]$NoFrameGen, [Parameter(ValueFromRemainingArguments = $true)]$Rest)
$ErrorActionPreference = 'Stop'
$hostDir = Join-Path $PSScriptRoot '..\d3d12\target\diag'
$config = Join-Path $hostDir 'PqpNavi.test.ini'
if ([IO.File]::ReadAllText($config) -cne [IO.File]::ReadAllText($env:STOPS_INI)) {
    throw 'The engine did not receive the selected pipeline playlist.'
}
Add-Content -LiteralPath (Join-Path $hostDir 'PqpNavi.log') -Value 'PIPELINE SWEEP complete: PASS stops=4/4 render=unobserved'
Start-Sleep -Milliseconds 500
'@
Set-Content -LiteralPath $launcher -Value $pass
$env:LOCALAPPDATA = $fixture.Local
$env:PQPNAVI_GAME_DIR = $fixture.Game
& $bat mandy collect $stops
if ($LASTEXITCODE -ne 0) { throw 'PASS collection failed' }
if ((Get-Content -LiteralPath (Join-Path $hostDir 'PqpNavi.log') -Raw).Trim() -ne 'old-log') { throw 'PASS collection did not restore the host log' }
$summary = Get-Content -LiteralPath (Join-Path $fixture.Game '_pqpnavi-test/collect-summary.txt') -Raw
if ($summary -notmatch 'pso_flush=unobserved') { throw 'summary implies a PSO flush' }
'pass_collection=passed'

$fail = @'
param([string]$Game, [string]$Data, [int]$Resolution, [switch]$NoFrameGen, [Parameter(ValueFromRemainingArguments = $true)]$Rest)
$ErrorActionPreference = 'Stop'
$hostDir = Join-Path $PSScriptRoot '..\d3d12\target\diag'
Add-Content -LiteralPath (Join-Path $hostDir 'PqpNavi.log') -Value 'PIPELINE SWEEP complete: FAIL stops=0/4 reason=fixture render=unobserved'
Start-Sleep -Milliseconds 500
'@
Set-Content -LiteralPath $launcher -Value $fail
$saveDir = Join-Path $fixture.Local 'Leonida/d3d12/data'
New-Item -ItemType Directory -Force $saveDir | Out-Null
Set-Content -LiteralPath (Join-Path $saveDir 'save.dat') -Value 'save'
$recoverPending = Join-Path $fixture.Game '_pqpnavi-test/pending'
$recoverHostDir = Join-Path $hostDir '_pqpnavi-test'
$recoverHostPending = Join-Path $recoverHostDir 'pending'
New-Item -ItemType Directory -Force $recoverHostDir | Out-Null
Set-Content -LiteralPath $recoverPending -Value 'old-token'
Set-Content -LiteralPath $recoverHostPending -Value 'old-token'
Set-Content -LiteralPath (Join-Path $hostDir 'PqpNavi.log') -Value 'interrupted'
$failOutput = & $bat mandy collect $stops 2>&1
if ($LASTEXITCODE -eq 0) { throw 'FAIL collection was accepted after recovery and an earlier PASS' }
if (($failOutput -join "`n") -notmatch 'Recovering an earlier test run') { throw 'the recovery guard was not exercised' }
if (($failOutput -join "`n") -notmatch 'no PIPELINE SWEEP complete: PASS marker') { throw 'the new run wrongly inherited recovery success' }
'own_pass_guard_after_recovery=passed'

Set-Content -LiteralPath (Join-Path $fixture.Game '_pqpnavi-test/PqpNavi.test.ini') -Value 'trace=0'
Set-Content -LiteralPath $launcher -Value "param(`$Game, `$Data, `$Resolution, [switch]`$NoFrameGen)`nexit 7"
& $bat mandy
$normalRc = $LASTEXITCODE
if ($normalRc -ne 7) { throw "normal engine exit code was not preserved: $normalRc" }
'normal_exit_code=passed'

$statePending = Join-Path $fixture.Game '_pqpnavi-test/pending'
$hostPendingDir = Join-Path $hostDir '_pqpnavi-test'
$hostPending = Join-Path $hostPendingDir 'pending'
New-Item -ItemType Directory -Force $hostPendingDir | Out-Null
Set-Content -LiteralPath $statePending -Value 'old-token'
Set-Content -LiteralPath $hostPending -Value 'old-token'
Set-Content -LiteralPath (Join-Path $hostDir 'PqpNavi.log') -Value 'interrupted'
$lockPath = Join-Path $fixture.Game '_pqpnavi-test/lock'
if (Test-Path -LiteralPath $lockPath) { Remove-Item -LiteralPath $lockPath -Force }
$dryOutput = & $bat mandy collect $stops dry-run
if ($LASTEXITCODE -ne 0) { throw 'read-only dry-run failed' }
if ($dryOutput -notcontains 'Desktop: visible') { throw 'Mandy collect did not select the visible desktop' }
if (-not (Test-Path -LiteralPath $statePending) -or -not (Test-Path -LiteralPath $hostPending)) { throw 'dry-run recovered pending state' }
if ((Get-Content -LiteralPath (Join-Path $hostDir 'PqpNavi.log') -Raw).Trim() -ne 'interrupted') { throw 'dry-run changed the host log' }
if (Test-Path -LiteralPath $lockPath) { throw 'dry-run created a lock' }
if (($dryOutput -join "`n") -match 'Recovering an earlier test run') { throw 'dry-run ran recovery' }
'read_only_dry_run=passed'
Remove-Item -LiteralPath $statePending, $hostPending -Force

$settings = New-Game 'settings'
New-Item -ItemType Directory -Force (Join-Path $settings.Game 'darner/data') | Out-Null
Set-Content -LiteralPath (Join-Path $settings.Game 'darner/darner.exe') -Value 'fixture'
Set-Content -LiteralPath (Join-Path $settings.Game 'darner/darner-settings.txt') -Value 'original-darner'
Set-Content -LiteralPath (Join-Path $settings.Game 'darner/victory-settings.txt') -Value 'original-victory'
Set-Content -LiteralPath (Join-Path $settings.Game '_pqpnavi-test/PqpNavi.test.ini') -Value 'trace=0'
$env:LOCALAPPDATA = $settings.Local
$env:PQPNAVI_GAME_DIR = $settings.Game
& $bat darner dry-run
if ($LASTEXITCODE -ne 0) { throw 'settings fixture dry-run failed' }
Set-Content -LiteralPath (Join-Path $settings.Game 'darner/darner-settings.txt') -Value 'changed-darner'
Set-Content -LiteralPath (Join-Path $settings.Game '_pqpnavi-test/pending') -Value 'old-token'
& $bat darner restore
if ($LASTEXITCODE -ne 0) { throw 'settings recovery failed' }
if ((Get-Content -LiteralPath (Join-Path $settings.Game 'darner/darner-settings.txt') -Raw).Trim() -ne 'original-darner') { throw 'settings were not restored' }
$kept = @(Get-ChildItem -LiteralPath (Join-Path $settings.Game '_pqpnavi-test/kept-settings') -Recurse -Filter 'darner-settings.txt')
if ($kept.Count -ne 1 -or (Get-Content -LiteralPath $kept[0].FullName -Raw).Trim() -ne 'changed-darner') { throw 'interrupted settings were not kept' }
'interrupted_settings=passed'

$logFixture = New-Game 'logfail'
New-Item -ItemType Directory -Force (Join-Path $logFixture.Game 'mandy/scripts'), (Join-Path $logFixture.Game 'mandy/d3d12/target/diag') | Out-Null
$marker = Join-Path $root 'launcher-ran'
$fake = "param(`$Game, `$Data, `$Resolution, [switch]`$NoFrameGen)`nSet-Content -LiteralPath '$marker' -Value 'ran'"
Set-Content -LiteralPath (Join-Path $logFixture.Game 'mandy/scripts/play-d3d12.ps1') -Value $fake
$logHost = Join-Path $logFixture.Game 'mandy/d3d12/target/diag'
$logPath = Join-Path $logHost 'PqpNavi.log'
Set-Content -LiteralPath $logPath -Value 'old-log'
$env:LOCALAPPDATA = $logFixture.Local
$env:PQPNAVI_GAME_DIR = $logFixture.Game
$held = [IO.File]::Open($logPath, [IO.FileMode]::Open, [IO.FileAccess]::Read, [IO.FileShare]::Read)
try {
    $logOutput = & $bat mandy collect $stops 2>&1
    $logRc = $LASTEXITCODE
}
finally { $held.Dispose() }
if ($logRc -eq 0 -or (Test-Path -LiteralPath $marker)) { throw 'engine launched before the old host log was removed' }
if (($logOutput -join "`n") -notmatch 'Could not remove the previous host log') { throw 'log removal failure was not surfaced' }
'host_log_binding=passed'

$watchRoot = Join-Path $root 'watch'
$outside = Join-Path $root 'outside'
New-Item -ItemType Directory -Force $watchRoot, $outside | Out-Null
Copy-Item -LiteralPath (Join-Path $env:SystemRoot 'System32\cmd.exe') -Destination (Join-Path $watchRoot 'cmd.exe')
Copy-Item -LiteralPath (Join-Path $env:SystemRoot 'System32\cmd.exe') -Destination (Join-Path $outside 'cmd.exe')
$loop = Join-Path $watchRoot 'loop.bat'
$outsideLoop = Join-Path $outside 'loop.bat'
Set-Content -LiteralPath $loop -Value ":loop`r`ngoto loop"
Set-Content -LiteralPath $outsideLoop -Value ":loop`r`ngoto loop"
$env:PQPNAVI_COLLECT_PENDING = Join-Path $watchRoot 'pending'
$env:PQPNAVI_COLLECT_TOKEN = 'token'
$env:PQPNAVI_COLLECT_LOG = Join-Path $watchRoot 'PqpNavi.log'
$env:PQPNAVI_COLLECT_STOP = Join-Path $watchRoot 'stop'
$env:PQPNAVI_COLLECT_RESULT = Join-Path $watchRoot 'result'
$env:PQPNAVI_COLLECT_PROCS = 'victory.exe cmd.exe'
$env:PQPNAVI_COLLECT_PROC_DIRS = $watchRoot
Set-Content -LiteralPath $env:PQPNAVI_COLLECT_PENDING -Value 'token'
Set-Content -LiteralPath $env:PQPNAVI_COLLECT_LOG -Value ''
$rootProcess = Start-Process -FilePath (Join-Path $outside 'cmd.exe') -ArgumentList '/d /c loop.bat' -WorkingDirectory $outside -WindowStyle Hidden -PassThru
$env:PQPNAVI_COLLECT_ROOT_PID = [string]$rootProcess.Id
$target = Start-Process -FilePath (Join-Path $watchRoot 'cmd.exe') -ArgumentList '/d /c loop.bat' -WorkingDirectory $watchRoot -WindowStyle Hidden -PassThru
$bystander = Start-Process -FilePath (Join-Path $outside 'cmd.exe') -ArgumentList '/d /c loop.bat' -WorkingDirectory $outside -WindowStyle Hidden -PassThru
$pwsh = (Get-Process -Id $PID).Path
$watchArgs = '-NoProfile -NonInteractive -File "' + $helper + '" watch'
$watcher = Start-Process -FilePath $pwsh -ArgumentList $watchArgs -WindowStyle Hidden -PassThru
try {
    Start-Sleep -Milliseconds 500
    Set-Content -LiteralPath $env:PQPNAVI_COLLECT_LOG -Value 'PIPELINE SWEEP complete: PASS stops=4/4 render=unobserved'
    $deadline = (Get-Date).AddSeconds(25)
    while ((Get-Date) -lt $deadline -and -not (Test-Path -LiteralPath $env:PQPNAVI_COLLECT_RESULT)) { Start-Sleep -Milliseconds 250 }
    $close = (Get-Content -LiteralPath $env:PQPNAVI_COLLECT_RESULT -Raw).Trim()
    if (-not $close.StartsWith('manual-close-required:') -or $close -notmatch 'not tracked to this run') { throw "watcher did not report the missed parent chain: $close" }
    if ($null -eq (Get-Process -Id $target.Id -ErrorAction SilentlyContinue)) { throw 'watcher force-closed the scoped process' }
    if ($null -eq (Get-Process -Id $bystander.Id -ErrorAction SilentlyContinue)) { throw 'watcher closed an unrelated process' }
}
finally {
    # These hidden processes belong to this test fixture.
    foreach ($process in @($rootProcess, $target, $bystander, $watcher)) {
        if ($null -ne (Get-Process -Id $process.Id -ErrorAction SilentlyContinue)) { Stop-Process -Id $process.Id -Force -ErrorAction SilentlyContinue }
    }
}
'missed_chain_manual_close=passed'

$env:PQPNAVI_COLLECT_ROOT_PID = 'not-a-pid'
$null = & pwsh -NoProfile -NonInteractive -File $helper watch 2>&1
if ($LASTEXITCODE -eq 0) { throw 'invalid watcher root was accepted' }
$watchError = (Get-Content -LiteralPath $env:PQPNAVI_COLLECT_RESULT -Raw).Trim()
if (-not $watchError.StartsWith('error:')) { throw 'watcher error was not recorded' }
'watcher_error=passed'

"FIXTURE=$root"
