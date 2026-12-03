@echo off
rem cmd reads a batch file a line at a time while it runs, so an edit to this file during a run would change what the
rem run does next. A launcher therefore runs from a copy of its own in %TEMP%, made before it reads further; copies a
rem day old are deleted under the lock.
if not "%~1"=="__private" if not "%~1"=="__supervise" (
    for %%C in ("%TEMP%\PqpNavi-test-%RANDOM%%RANDOM%.bat") do (
        type "%~f0" > "%%~C" || exit /b 1
        "%%~C" __private "%~dp0" %*
    )
)
setlocal EnableExtensions
set "SELF=%~f0"
if "%~1"=="__private" (
    set "RUNNER_DIR=%~2"
    call :args "%~3" "%~4"
)
rem Runs GTA 6 once in one of its engines with PqpNavi's test settings and then puts the user's own files back,
rem whichever way the game ends. Each engine lives in its own folder of the game folder and starts the way its own
rem README says; its saves and settings are copied first and put back afterwards, so a test drive changes no save.
rem PqpNavi is installed in the game folder (gta6-install): the title's libHttpClient.GDK.dll is a proxy that loads
rem PqpNavi6.dll from there in every engine. PqpNavi's test pad answers the host's XInput polls only as the host's own
rem xinput1_4.dll, which the host loads from its own folder, so a run puts the build there (_pqpnavi-test\xinput1_4.dll,
rem or the installed PqpNavi6.dll when no build is staged) and moves the installed PqpNavi6.dll aside, so the proxy
rem loads nothing and each process runs one PqpNavi. PqpNavi reads its ini files and the pending mark
rem (_pqpnavi-test\pending) and writes PqpNavi.log beside itself: those go to the host's folder too.
rem Test runs use Mandy only. Foxhound and Leila run on the user's desktop and take the foreground, so they are
rem refused; their entries below remain so a run of theirs that never put its files back still can.
rem   foxhound  foxhound\Foxhound.exe --play: the saved launcher.ini settings and the shader and pipeline caches built
rem             with them. Host foxhound\victory.exe. Saves %LOCALAPPDATA%\victory\data; settings
rem             %LOCALAPPDATA%\foxhound\launcher.ini and controls.txt, %LOCALAPPDATA%\victory\victory-settings.txt.
rem   mandy     mandy\scripts\play-d3d12.ps1 -Game <game folder> -Resolution 1080 -NoFrameGen: builds
rem             mandy\d3d12\target\diag\leonida.exe, the host, when it is missing, translates the shaders and runs the
rem             title with its Series X profile at 1080 lines; PQPNAVI_MANDY_ARGS adds this PC's switches (-Adapter 4090 where
rem             Windows' default card is a virtual one). Saves and the title's settings
rem             %LOCALAPPDATA%\Leonida\d3d12\data.
rem   leila     leila\leila.exe opens its window, and PLAY there starts its engine, which it unpacks as
rem             %LOCALAPPDATA%\Leila\engine\victory.exe, the host. Saves %LOCALAPPDATA%\Leila\data; settings
rem             %APPDATA%\Leila\config.json and %LOCALAPPDATA%\Leila\bindings.ini.
rem If an earlier run never got to put the files back, they go back before anything else, for the engine that run
rem used; the saves as they are then (a normal launch may have saved since) are first copied to
rem _pqpnavi-test\kept-saves\<date-time>, so no save is lost.
rem The test files are applied, the game run and the files put back by a supervisor this launcher starts without a
rem window (its output goes to _pqpnavi-test\supervisor.log, shown here when it ends), so closing or killing this
rem launcher still restores them when the engine's processes have ended. Mandy runs the game on a desktop of its own
rem (WinSta0\PqpNaviTest). Only the status window is on the user's desktop; it shows the course name from
rem PQPNAVI_TEST_COURSE when set. The supervisor inherits the lock, and the
rem game gets this run's token (PQPNAVI_TEST_RUN, also in the pending mark): PqpNavi turns its test behaviour on only
rem when the two match, so test files left behind do nothing in a normal launch.
rem The test files (PqpNavi.test.ini, and xinput1_4.dll and PqpNavi.ini when given) come from _pqpnavi-test, or
rem from the folder PQPNAVI_TEST_FILES names, so runs of several callers do not take each other's files.
rem   PqpNavi-test.bat [engine]           run with PqpNavi.test.ini (requires it unless dry-run)
rem   PqpNavi-test.bat [engine] dry-run   back up, apply and restore the files without starting the game
rem   PqpNavi-test.bat restore            only put back what an interrupted run left
rem engine: mandy, the default and the only one that runs.

if defined PQPNAVI_GAME_DIR (
    set "GAME_DIR=%PQPNAVI_GAME_DIR%"
) else if exist "%RUNNER_DIR%game_scarlett_master.exe" (
    set "GAME_DIR=%RUNNER_DIR%"
) else (
    set "GAME_DIR=G:\Games\GTA.6.Recomp-InsaneRamZes"
)
if "%GAME_DIR:~-1%"=="\" set "GAME_DIR=%GAME_DIR:~0,-1%"

if not exist "%GAME_DIR%\game_scarlett_master.exe" (
    echo Missing "%GAME_DIR%\game_scarlett_master.exe".
    exit /b 1
)
if /i not "%MODE%"=="" if /i not "%MODE%"=="dry-run" if /i not "%MODE%"=="restore" (
    echo Unknown engine or mode "%MODE%": PqpNavi-test.bat [mandy] [dry-run], or PqpNavi-test.bat restore.
    exit /b 1
)
call :engine "%ENGINE%" || exit /b 1

set "STATE=%GAME_DIR%\_pqpnavi-test"
set "BACKUP=%STATE%\backup"
set "PENDING=%STATE%\pending"

set "TEST_FILES=xinput1_4.dll PqpNavi.ini PqpNavi.test.ini"
set "HOST_FILES=%TEST_FILES% PqpNavi.log"
set "INSTALLED=%BACKUP%\installed\PqpNavi6.dll"

if "%~1"=="__supervise" goto supervise

rem One test run on this PC at a time, of either game: the lock file stays open for writing while a run lasts, from
rem the check for other games to the end of the run, and no second launcher can open it. gtaIV\tools\PqpNavi-test.bat
rem and pqpnavi-test-launch.exe use the same file. Child processes inherit the handle, so a launcher killed mid-run
rem keeps the lock until they exit.
if not exist "%STATE%" md "%STATE%"
set "LOCK_DIR=%ProgramData%\PqpNavi"
if not exist "%LOCK_DIR%" md "%LOCK_DIR%"
set "LOCKED="
2>nul (
    9>"%LOCK_DIR%\test-run.lock" (
        set "LOCKED=1"
        call :main
    )
)
set "RC=%ERRORLEVEL%"
if not defined LOCKED (
    echo Another PqpNavi test run, of GTA IV or GTA 6, is in progress; nothing was changed.
    exit /b 2
)
exit /b %RC%

rem The engine is the first argument when it names one; the mode follows it, or is the first argument.
:args
set "ENGINE=mandy"
set "MODE=%~1"
for %%E in (foxhound mandy leila) do if /i "%~1"=="%%E" (
    set "ENGINE=%%E"
    set "MODE=%~2"
)
exit /b 0

rem Sets what a run in engine %1 starts, waits for, backs up, and where its host program runs.
:engine
for %%E in (foxhound mandy leila) do if /i "%~1"=="%%E" goto engine_%%E
echo Unknown engine "%~1": foxhound, mandy or leila.
exit /b 1

:engine_foxhound
set "ENGINE=foxhound"
set "GAME_DESKTOP="
set "ENGINE_DIR=%GAME_DIR%\foxhound"
set "LAUNCHER=%GAME_DIR%\foxhound\Foxhound.exe"
set "HOST_DIR=%GAME_DIR%\foxhound"
set "PROCS=Foxhound.exe victory.exe"
set "PROC_DIRS=%GAME_DIR%\foxhound"
set SETTINGS="%LOCALAPPDATA%\foxhound\launcher.ini" "%LOCALAPPDATA%\foxhound\controls.txt" "%LOCALAPPDATA%\victory\victory-settings.txt"
set "SAVES=%LOCALAPPDATA%\victory\data"
exit /b 0

:engine_mandy
set "ENGINE=mandy"
set "GAME_DESKTOP=PqpNaviTest"
set "ENGINE_DIR=%GAME_DIR%\mandy"
set "LAUNCHER=%GAME_DIR%\mandy\scripts\play-d3d12.ps1"
set "HOST_DIR=%GAME_DIR%\mandy\d3d12\target\diag"
set "PROCS=leonida.exe leonida_sm.exe"
set "PROC_DIRS=%GAME_DIR%\mandy"
set "SETTINGS="
set "MANDY_DATA=%LOCALAPPDATA%\Leonida\d3d12"
set "SAVES=%LOCALAPPDATA%\Leonida\d3d12\data"
exit /b 0

:engine_leila
set "ENGINE=leila"
set "GAME_DESKTOP="
set "ENGINE_DIR=%GAME_DIR%\leila"
set "LAUNCHER=%GAME_DIR%\leila\leila.exe"
set "HOST_DIR=%LOCALAPPDATA%\Leila\engine"
set "PROCS=leila.exe victory.exe"
set "PROC_DIRS=%GAME_DIR%\leila|%LOCALAPPDATA%\Leila\engine"
set SETTINGS="%APPDATA%\Leila\config.json" "%LOCALAPPDATA%\Leila\bindings.ini"
set "SAVES=%LOCALAPPDATA%\Leila\data"
exit /b 0

:main
forfiles /p "%TEMP%" /m PqpNavi-test-*.bat /d -1 /c "cmd /d /c del /f /q @path" >nul 2>&1
call :wait_others || exit /b 1
if exist "%PENDING%" call :recover || exit /b 1
if /i "%MODE%"=="restore" exit /b 0
if /i not "%ENGINE%"=="mandy" (
    echo Test runs use Mandy only: %ENGINE% runs on your desktop and takes the foreground. Run PqpNavi-test.bat mandy.
    exit /b 1
)
if not exist "%LAUNCHER%" (
    echo Missing "%LAUNCHER%": the %ENGINE% engine goes in "%ENGINE_DIR%".
    exit /b 1
)
if not exist "%GAME_DIR%\libHttpClient.GDK.orig.dll" (
    echo PqpNavi is not installed in "%GAME_DIR%": run gta6-install install "%GAME_DIR%" first.
    exit /b 1
)

set "TEST_SOURCE=%STATE%"
if defined PQPNAVI_TEST_FILES set "TEST_SOURCE=%PQPNAVI_TEST_FILES%"
if not exist "%RUNNER_DIR%PqpNavi-launch.cs" (
    echo Missing "%RUNNER_DIR%PqpNavi-launch.cs".
    exit /b 1
)
set "DRY_RUN="
if /i "%MODE%"=="dry-run" set "DRY_RUN=1"
if not defined DRY_RUN if not exist "%TEST_SOURCE%\PqpNavi.test.ini" (
    echo Missing "%TEST_SOURCE%\PqpNavi.test.ini".
    exit /b 1
)

rem Everything is backed up before the pending mark, and nothing changes before it.
if exist "%BACKUP%" rd /s /q "%BACKUP%"
if exist "%BACKUP%" goto backup_failed
md "%BACKUP%\game" || goto backup_failed
md "%BACKUP%\local" || goto backup_failed
md "%BACKUP%\installed" || goto backup_failed
(echo %ENGINE%)>"%BACKUP%\engine.txt" || goto backup_failed
type nul > "%BACKUP%\absent_game.txt" || goto backup_failed
type nul > "%BACKUP%\absent_local.txt" || goto backup_failed

for %%F in (%HOST_FILES%) do (
    if exist "%HOST_DIR%\%%F" (
        copy /y "%HOST_DIR%\%%F" "%BACKUP%\game\%%F" >nul || goto backup_failed
    ) else (
        >>"%BACKUP%\absent_game.txt" echo %%F
    )
)

if defined SETTINGS for %%F in (%SETTINGS%) do call :backup_one "%%~F" "%BACKUP%\local\%%~nxF" || goto backup_failed
if exist "%SAVES%\" (
    robocopy "%SAVES%" "%BACKUP%\saves" /MIR /COPY:DAT /DCOPY:DAT /R:2 /W:1 /NFL /NDL /NJH /NJS /NP >nul
    if errorlevel 8 goto backup_failed
) else (
    type nul > "%BACKUP%\saves-absent" || goto backup_failed
)

set "PQPNAVI_TEST_RUN=%RANDOM%%RANDOM%-%RANDOM%%RANDOM%-%RANDOM%%RANDOM%"
(echo %PQPNAVI_TEST_RUN%)>"%PENDING%" || goto backup_failed

rem The supervisor runs with no window and no tie to this console (CREATE_NO_WINDOW), on the engine's desktop, and
rem inherits this launcher's handles, the lock among them. The desktop lasts while this launcher or a process on it
rem runs.
set "PQPNAVI_SELF=%SELF%"
set "PQPNAVI_SUPERVISOR_PID="
set "PQPNAVI_STATUS_PS=$ErrorActionPreference = 'Stop'; Add-Type -AssemblyName System.Windows.Forms; $refs = [IO.Directory]::GetFiles((Join-Path $PSHOME 'ref'), '*.dll') + @([System.Windows.Forms.Form], [System.Windows.Forms.Message], [System.Drawing.Font]).Assembly.Location + (Join-Path $PSHOME 'System.Private.Windows.Core.dll'); Add-Type -Path (Join-Path $env:RUNNER_DIR 'PqpNavi-launch.cs') -ReferencedAssemblies $refs"
set "SUPERVISOR_LOG=%STATE%\supervisor.log"
if exist "%SUPERVISOR_LOG%" del /f /q "%SUPERVISOR_LOG%"
pwsh -NoProfile -NonInteractive -Command ". ([scriptblock]::Create($env:PQPNAVI_STATUS_PS)); $q = [char]34; $status = ''; if ($env:GAME_DESKTOP -and -not $env:DRY_RUN) { $body = $env:PQPNAVI_STATUS_PS + '; [PqpLaunch]::Status()'; $status = $q + [Environment]::ProcessPath + $q + ' -NoProfile -NonInteractive -Sta -EncodedCommand ' + [Convert]::ToBase64String([Text.Encoding]::Unicode.GetBytes($body)) }; exit [PqpLaunch]::Run($q + $env:ComSpec + $q + ' /d /c ' + $q + $q + $env:PQPNAVI_SELF + $q + ' __supervise >' + $q + $env:SUPERVISOR_LOG + $q + ' 2>&1' + $q, [string]$env:GAME_DESKTOP, $status)"
set "RC=%ERRORLEVEL%"
if exist "%SUPERVISOR_LOG%" type "%SUPERVISOR_LOG%"
exit /b %RC%

rem Puts back the files of the run whose pending mark is in place, for the engine it ran in.
:recover
set "RUN_ENGINE=%ENGINE%"
set "BACKUP_ENGINE="
if exist "%BACKUP%\engine.txt" set /p BACKUP_ENGINE=<"%BACKUP%\engine.txt"
if not defined BACKUP_ENGINE (
    echo An earlier test run left "%PENDING%" without its engine in "%BACKUP%\engine.txt"; nothing was put back.
    exit /b 1
)
call :engine "%BACKUP_ENGINE%" || exit /b 1
call :wait_game || exit /b 1
set "KEEP_CURRENT=1"
call :restore || exit /b 1
set "KEEP_CURRENT="
call :engine "%RUN_ENGINE%"
exit /b 0

:supervise
set "MARK="
if exist "%PENDING%" set /p MARK=<"%PENDING%"
if not defined PQPNAVI_TEST_RUN (
    echo Only PqpNavi-test.bat starts a supervisor.
    exit /b 1
)
if not "%MARK%"=="%PQPNAVI_TEST_RUN%" (
    echo Only PqpNavi-test.bat starts a supervisor.
    exit /b 1
)

rem Move the installed connector aside, apply the test files present in _pqpnavi-test beside the host (the installed
rem connector as its xinput1_4.dll when no build is staged), mark the run for PqpNavi there, and wipe a stale
rem PqpNavi.log.
if exist "%GAME_DIR%\PqpNavi6.dll" (
    move "%GAME_DIR%\PqpNavi6.dll" "%INSTALLED%" >nul || goto apply_failed
)
if not exist "%HOST_DIR%\_pqpnavi-test\" md "%HOST_DIR%\_pqpnavi-test" || goto apply_failed
(echo %PQPNAVI_TEST_RUN%)>"%HOST_DIR%\_pqpnavi-test\pending" || goto apply_failed
for %%F in (%TEST_FILES%) do (
    if exist "%TEST_SOURCE%\%%F" (
        copy /y "%TEST_SOURCE%\%%F" "%HOST_DIR%\%%F" >nul || goto apply_failed
    )
)
if not exist "%TEST_SOURCE%\xinput1_4.dll" if exist "%INSTALLED%" (
    copy /y "%INSTALLED%" "%HOST_DIR%\xinput1_4.dll" >nul || goto apply_failed
)
if exist "%HOST_DIR%\PqpNavi.log" del "%HOST_DIR%\PqpNavi.log"

set "RUN_RC=0"
if defined DRY_RUN goto ran
call :play_%ENGINE%

:ran
call :wait_game || exit /b 1
call :restore || exit /b 1
exit /b %RUN_RC%

rem Mandy's own start; the script returns when the game ends. Its data folder is named, so it is the one backed up. A
rem test drive keeps the Series X profile the user plays, so the pipelines it records are the ones play uses, at a
rem fixed 1080-line render height and without frame generation: the profile's default output with frame generation
rem took 29-34 GB of a 32 GB PC before the card was removed.
:play_mandy
powershell -NoProfile -ExecutionPolicy Bypass -File "%LAUNCHER%" -Game "%GAME_DIR%" -Data "%MANDY_DATA%" -Resolution 1080 -NoFrameGen %PQPNAVI_MANDY_ARGS%
set "RUN_RC=%ERRORLEVEL%"
exit /b 0

:backup_one
if exist "%~1" (
    copy /y "%~1" "%~2" >nul || exit /b 1
) else (
    >>"%BACKUP%\absent_local.txt" echo %~1^|%~2
)
exit /b 0

:backup_failed
echo Could not back up the current files; nothing was changed.
exit /b 1

:apply_failed
echo Could not apply the test settings; putting the previous files back.
call :restore
exit /b 1

rem This PC holds one game at a time: before it recovers or starts anything, a run waits, holding the lock, while GTA IV
rem or any GTA 6 engine of this game folder runs (Foxhound and its host, Mandy's hosts leonida.exe and the Smooth Motion
rem copy leonida_sm.exe, Leila and the host it unpacks, Darner), whichever engine this run uses.
:wait_others
pwsh -NoProfile -NonInteractive -Command "$engines = @{ ([IO.Path]::Combine($env:GAME_DIR, 'foxhound')) = 'Foxhound.exe', 'victory.exe'; ([IO.Path]::Combine($env:GAME_DIR, 'mandy')) = 'leonida.exe', 'leonida_sm.exe'; ([IO.Path]::Combine($env:GAME_DIR, 'leila')) = @('leila.exe'); ([IO.Path]::Combine($env:GAME_DIR, 'darner')) = @('darner.exe'); ([IO.Path]::Combine($env:LOCALAPPDATA, 'Leila', 'engine')) = @('victory.exe') }; $said = $false; while ($true) { $busy = @(Get-CimInstance Win32_Process -ErrorAction Stop | Where-Object { $n = $_.Name; $p = $_.ExecutablePath; $n -in 'GTAIV.exe', 'LaunchGTAIV.exe' -or @($engines.GetEnumerator() | Where-Object { $n -in $_.Value -and (-not $p -or $p.StartsWith([IO.Path]::GetFullPath($_.Key).TrimEnd('\') + '\', [StringComparison]::OrdinalIgnoreCase)) }).Count }); if (-not $busy.Count) { break }; if (-not $said) { 'Another game is running (' + (($busy.Name | Sort-Object -Unique) -join ', ') + '); this run starts once it has closed.'; $said = $true }; Start-Sleep -Seconds 5 }" || (
    echo Could not tell whether another game runs; nothing was changed.
    exit /b 1
)
exit /b 0

rem Waits while one of the engine's processes runs from one of its folders; another install's do not count. One whose
rem path cannot be read any more (a process being torn down still holds its files) counts until it is gone.
:wait_game
pwsh -NoProfile -NonInteractive -Command "$d = $env:PROC_DIRS -split '\|' | ForEach-Object { [IO.Path]::GetFullPath($_).TrimEnd('\') + '\' }; $n = $env:PROCS -split ' '; while (@(Get-CimInstance Win32_Process -ErrorAction Stop | Where-Object { $p = $_.ExecutablePath; $n -contains $_.Name -and (-not $p -or @($d | Where-Object { $p.StartsWith($_, [StringComparison]::OrdinalIgnoreCase) }).Count) }).Count) { Start-Sleep -Seconds 2 }" || (
    echo Could not tell whether the game still runs; the files stay as they are.
    exit /b 1
)
exit /b 0

:restore
call :keep_current || (
    echo Could not keep a copy of the current saves; nothing was put back, and the test settings stay marked pending.
    exit /b 1
)
set "FAILED="
if exist "%HOST_DIR%\PqpNavi.log" copy /y "%HOST_DIR%\PqpNavi.log" "%STATE%\last-run.log" >nul

for %%F in (%HOST_FILES%) do (
    if exist "%BACKUP%\game\%%F" (
        copy /y "%BACKUP%\game\%%F" "%HOST_DIR%\%%F" >nul || set "FAILED=1"
    ) else (
        if exist "%HOST_DIR%\%%F" del /f /q "%HOST_DIR%\%%F" >nul 2>&1
        if exist "%HOST_DIR%\%%F" set "FAILED=1"
    )
)
if exist "%HOST_DIR%\_pqpnavi-test\pending" del /f /q "%HOST_DIR%\_pqpnavi-test\pending" >nul 2>&1
if exist "%HOST_DIR%\_pqpnavi-test\pending" set "FAILED=1"
if exist "%HOST_DIR%\_pqpnavi-test\" rd "%HOST_DIR%\_pqpnavi-test" >nul 2>&1
if exist "%INSTALLED%" (
    move /y "%INSTALLED%" "%GAME_DIR%\PqpNavi6.dll" >nul || set "FAILED=1"
)

if defined SETTINGS for %%F in (%SETTINGS%) do call :restore_one "%%~F" "%BACKUP%\local\%%~nxF"
if exist "%BACKUP%\saves\" (
    robocopy "%BACKUP%\saves" "%SAVES%" /MIR /COPY:DAT /DCOPY:DAT /R:2 /W:1 /NFL /NDL /NJH /NJS /NP >nul
    if errorlevel 8 set "FAILED=1"
    rem The mirror changes files inside folders it keeps, which moves those folders' times; this puts them back.
    robocopy "%BACKUP%\saves" "%SAVES%" /E /DCOPY:T /XF * /R:2 /W:1 /NFL /NDL /NJH /NJS /NP >nul
    if errorlevel 8 set "FAILED=1"
) else if exist "%BACKUP%\saves-absent" (
    if exist "%SAVES%\" rd /s /q "%SAVES%"
    if exist "%SAVES%\" set "FAILED=1"
)

if defined FAILED (
    echo Could not put every previous file back; the test settings stay marked pending and the next launch retries.
    exit /b 1
)
del /f /q "%PENDING%" >nul 2>&1
if exist "%PENDING%" (
    echo Restored the previous files but could not clear the pending mark: %PENDING%
    exit /b 1
)
exit /b 0

rem Before a recovery puts the saves of an earlier run back, copies the saves as they are now (a normal launch may
rem have saved since that run) to _pqpnavi-test\kept-saves\<date-time>.
:keep_current
if not defined KEEP_CURRENT exit /b 0
if not exist "%SAVES%\" exit /b 0
set "STAMP="
for /f "usebackq delims=" %%T in (`pwsh -NoProfile -NonInteractive -Command "Get-Date -Format yyyyMMdd-HHmmss"`) do set "STAMP=%%T"
if not defined STAMP exit /b 1
set "KEPT=%STATE%\kept-saves\%STAMP%"
robocopy "%SAVES%" "%KEPT%" /E /COPY:DAT /DCOPY:DAT /R:2 /W:1 /NFL /NDL /NJH /NJS /NP >nul
if errorlevel 8 exit /b 1
echo Recovering an earlier test run: the saves as they were before it are kept in "%KEPT%".
exit /b 0

:restore_one
if exist "%~2" (
    if not exist "%~dp1" md "%~dp1" >nul 2>&1
    copy /y "%~2" "%~1" >nul || set "FAILED=1"
) else (
    for /f "usebackq tokens=1 delims=|" %%A in ("%BACKUP%\absent_local.txt") do (
        if /i "%%A"=="%~1" if exist "%~1" (
            del /f /q "%~1" >nul 2>&1
            if exist "%~1" set "FAILED=1"
        )
    )
)
exit /b 0
