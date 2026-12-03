@echo off
rem cmd reads a batch file a line at a time while it runs, so an edit to this file during a run would change what the
rem run does next. A launcher therefore runs from a copy of its own in %TEMP%, made before it reads further; copies a
rem day old are deleted under the lock.
setlocal EnableDelayedExpansion
set "PQPNAVI_WRAPPER="
if not "%~1"=="__private" if not "%~1"=="__supervise" (
    set "PQPNAVI_WRAPPER=1"
    for %%C in ("%TEMP%\PqpNavi-test-%RANDOM%%RANDOM%.bat") do (
        type "%~f0" > "%%~C" || exit /b 1
        call "%%~C" __private "%~dp0" %*
        set "PQPNAVI_WRAPPER_RC=!ERRORLEVEL!"
    )
)
if defined PQPNAVI_WRAPPER endlocal & exit /b %PQPNAVI_WRAPPER_RC%
endlocal
setlocal EnableExtensions DisableDelayedExpansion
set "SELF=%~f0"
if "%~1"=="__private" (
    set "RUNNER_DIR=%~2"
    call :args "%~3" "%~4" "%~5" "%~6" || exit /b 1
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
rem   foxhound  foxhound\Foxhound.exe --play: the saved launcher.ini settings and the shader and pipeline caches built
rem             with them. Host foxhound\victory.exe. Saves %LOCALAPPDATA%\victory\data; settings
rem             %LOCALAPPDATA%\foxhound\launcher.ini and controls.txt, %LOCALAPPDATA%\victory\victory-settings.txt.
rem   mandy     mandy\scripts\play-d3d12.ps1 -Game <game folder> -Resolution 1080 -NoFrameGen: builds
rem             mandy\d3d12\target\diag\leonida.exe, the host, when it is missing, translates the shaders and runs the
rem             title with its Series X profile at 1080 lines; PQPNAVI_MANDY_ARGS adds this PC's switches (-Adapter 4090 where
rem             Windows' default card is a virtual one). Saves and the title's settings
rem             %LOCALAPPDATA%\Leonida\d3d12\data.
rem   darner    darner\darner.exe play <game folder>\game_scarlett_master.exe: the saved Darner settings and the
rem             shader and pipeline caches under darner\cache. Host darner.exe. Saves darner\data; settings
rem             darner\darner-settings.txt and darner\victory-settings.txt.
rem   leila     leila\leila.exe opens its window, and PLAY there starts its engine, which it unpacks as
rem             %LOCALAPPDATA%\Leila\engine\victory.exe, the host. Saves %LOCALAPPDATA%\Leila\data; settings
rem             %APPDATA%\Leila\config.json and %LOCALAPPDATA%\Leila\bindings.ini.
rem If an earlier run never got to put the files back, they go back before anything else, for the engine that run
rem used; the saves as they are then (a normal launch may have saved since) are first copied to
rem _pqpnavi-test\kept-saves\<date-time>, so no save is lost.
rem The test files are applied, the game run and the files put back by a supervisor this launcher starts without a
rem window (its output goes to _pqpnavi-test\supervisor.log, shown here when it ends), so closing or killing this
rem launcher still restores them when the engine's processes have ended. An engine that starts the game without a
rem click (mandy) runs it on a desktop of its own (WinSta0\PqpNaviTest), which nobody sees: no window on the user's
rem screen or taskbar, and no focus taken; a runner-started PqpNavi speaks with its window behind. Leila's PLAY button
rem needs the user's desktop. The supervisor inherits the lock, and the
rem game gets this run's token (PQPNAVI_TEST_RUN, also in the pending mark): PqpNavi turns its test behaviour on only
rem when the two match, so test files left behind do nothing in a normal launch.
rem The test files (PqpNavi.test.ini, and xinput1_4.dll and PqpNavi.ini when given) come from _pqpnavi-test, or
rem from the folder PQPNAVI_TEST_FILES names, so runs of several callers do not take each other's files.
rem   PqpNavi-test.bat [engine]                     run with PqpNavi.test.ini (requires it unless dry-run)
rem   PqpNavi-test.bat [engine] dry-run             back up, apply and restore the files without starting the game
rem   PqpNavi-test.bat [engine] collect <stops-ini> [dry-run]
rem                                               collect pipelines from repeated pipeline_stop lines
rem   PqpNavi-test.bat restore                      only put back what an interrupted run left
rem Collect dry-run is read-only and does not recover an interrupted run. A collect run succeeds only when its own
rem log has PIPELINE SWEEP complete: PASS. The watcher closes only tracked run children, gracefully. If graceful
rem close cannot finish, close the game manually. Mandy collect uses the visible desktop for that manual close.
rem PSO flush is not observed.
rem engine: foxhound (the default), mandy, darner or leila. Collect supports foxhound, mandy and darner.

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
if /i not "%MODE%"=="" if /i not "%MODE%"=="dry-run" if /i not "%MODE%"=="restore" if /i not "%MODE%"=="collect" (
    echo Unknown engine or mode "%MODE%": PqpNavi-test.bat [foxhound^|mandy^|darner^|leila] [dry-run], PqpNavi-test.bat [foxhound^|mandy^|darner] collect <stops-ini> [dry-run], or PqpNavi-test.bat restore.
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

set "TEST_SOURCE=%STATE%"
if defined PQPNAVI_TEST_FILES set "TEST_SOURCE=%PQPNAVI_TEST_FILES%"

if /i "%MODE%"=="collect" if defined COLLECT_DRY_RUN (
    call :collect_check
    if errorlevel 1 exit /b 1
    call :collect_plan
    if errorlevel 1 exit /b 1
    exit /b 0
)

rem One launcher at a time: the lock file stays open for writing while a run lasts, and no second launcher can
rem open it. Child processes inherit the handle, so a launcher killed mid-run keeps the lock until exit.
if not exist "%STATE%" md "%STATE%"
set "LOCKED="
2>nul (
    9>"%STATE%\lock" (
        set "LOCKED=1"
        call :main
    )
)
set "RC=%ERRORLEVEL%"
if not defined LOCKED (
    echo Another PqpNavi GTA 6 test run is in progress; nothing was changed.
    exit /b 2
)
exit /b %RC%

rem The engine is the first argument when it names one; the mode follows it, or is the first argument.
:args
set "ENGINE=foxhound"
set "MODE=%~1"
set "STOPS_INI="
set "COLLECT_EXTRA="
set "COLLECT_DRY_RUN="
for %%E in (foxhound mandy darner leila) do if /i "%~1"=="%%E" (
    set "ENGINE=%%E"
    set "MODE=%~2"
    set "STOPS_INI=%~3"
    set "COLLECT_EXTRA=%~4"
)
if /i "%MODE%"=="collect" (
    if /i "%~1"=="collect" (
        set "STOPS_INI=%~2"
        set "COLLECT_EXTRA=%~3"
    )
    if not defined STOPS_INI (
        echo Usage: PqpNavi-test.bat [foxhound^|mandy^|darner] collect <stops-ini> [dry-run].
        exit /b 1
    )
    if defined COLLECT_EXTRA if /i not "%COLLECT_EXTRA%"=="dry-run" (
        echo Unknown collect option "%COLLECT_EXTRA%": only dry-run is accepted.
        exit /b 1
    )
    if /i "%COLLECT_EXTRA%"=="dry-run" set "COLLECT_DRY_RUN=1"
)
exit /b 0

rem Sets what a run in engine %1 starts, waits for, backs up, and where its host program runs.
:engine
for %%E in (foxhound mandy darner leila) do if /i "%~1"=="%%E" goto engine_%%E
echo Unknown engine "%~1": foxhound, mandy, darner or leila.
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
set "COLLECT_BOOK_ENV=VICTORY_PIPELINE_BOOK"
set "COLLECT_CACHE_DIR=%LOCALAPPDATA%\victory\cache"
exit /b 0

:engine_mandy
set "ENGINE=mandy"
set "GAME_DESKTOP="
if /i not "%MODE%"=="collect" set "GAME_DESKTOP=PqpNaviTest"
set "ENGINE_DIR=%GAME_DIR%\mandy"
set "LAUNCHER=%GAME_DIR%\mandy\scripts\play-d3d12.ps1"
set "HOST_DIR=%GAME_DIR%\mandy\d3d12\target\diag"
set "PROCS=leonida.exe"
set "PROC_DIRS=%GAME_DIR%\mandy"
set "SETTINGS="
set "MANDY_DATA=%LOCALAPPDATA%\Leonida\d3d12"
set "SAVES=%LOCALAPPDATA%\Leonida\d3d12\data"
set "COLLECT_BOOK_ENV=LEONIDA_PIPELINE_BOOK"
set "COLLECT_CACHE_DIR=%MANDY_DATA%\cache-2"
exit /b 0

:engine_darner
set "ENGINE=darner"
set "GAME_DESKTOP="
set "ENGINE_DIR=%GAME_DIR%\darner"
set "LAUNCHER=%GAME_DIR%\darner\darner.exe"
set "HOST_DIR=%GAME_DIR%\darner"
set "PROCS=darner.exe victory.exe"
set "PROC_DIRS=%GAME_DIR%\darner"
set SETTINGS="%ENGINE_DIR%\darner-settings.txt" "%ENGINE_DIR%\victory-settings.txt"
set "SAVES=%ENGINE_DIR%\data"
set "COLLECT_BOOK_ENV=DARNER_PIPELINE_BOOK"
set "COLLECT_CACHE_DIR=%ENGINE_DIR%\cache"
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
set "COLLECT_BOOK_ENV="
set "COLLECT_CACHE_DIR="
exit /b 0

:main
forfiles /p "%TEMP%" /m PqpNavi-test-*.bat /d -1 /c "cmd /d /c del /f /q @path" >nul 2>&1
if exist "%PENDING%" call :recover || exit /b 1
if /i "%MODE%"=="restore" exit /b 0
if /i "%MODE%"=="collect" call :collect_check || exit /b 1
call :wait_game || exit /b 1
if not exist "%LAUNCHER%" (
    echo Missing "%LAUNCHER%": the %ENGINE% engine goes in "%ENGINE_DIR%".
    exit /b 1
)
if not exist "%GAME_DIR%\libHttpClient.GDK.orig.dll" (
    echo PqpNavi is not installed in "%GAME_DIR%": run gta6-install install "%GAME_DIR%" first.
    exit /b 1
)

if /i "%MODE%"=="collect" call :collect_stage_source || exit /b 1
set "DRY_RUN="
if /i "%MODE%"=="dry-run" set "DRY_RUN=1"
if not defined DRY_RUN if not exist "%TEST_SOURCE%\PqpNavi.test.ini" (
    echo Missing "%TEST_SOURCE%\PqpNavi.test.ini".
    exit /b 1
)
call :wait_gtaiv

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
set "PQPNAVI_LAUNCH_CS=using System; using System.Text; using System.Runtime.InteropServices; public static class PqpLaunch { [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)] struct SI { public int cb; public string reserved, desktop, title; public int x, y, w, h, cx, cy, fill, flags; public short show, reserved2; public IntPtr reserved3, stdin, stdout, stderr; } [StructLayout(LayoutKind.Sequential)] struct PI { public IntPtr process, thread; public int pid, tid; } [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern IntPtr CreateDesktopW(string name, IntPtr device, IntPtr mode, int flags, uint access, IntPtr sa); [DllImport("kernel32.dll", CharSet = CharSet.Unicode)] static extern bool CreateProcessW(string app, StringBuilder cmd, IntPtr pa, IntPtr ta, bool inherit, uint flags, IntPtr env, string dir, ref SI si, out PI pi); [DllImport("kernel32.dll")] static extern uint WaitForSingleObject(IntPtr h, uint ms); [DllImport("kernel32.dll")] static extern bool GetExitCodeProcess(IntPtr h, out uint code); public static int Run(string cmd, string desktop) { SI si = new SI(); si.cb = Marshal.SizeOf(si); if (desktop.Length != 0) { if (CreateDesktopW(desktop, IntPtr.Zero, IntPtr.Zero, 0, 0x10000000, IntPtr.Zero) == IntPtr.Zero) return -1; si.desktop = @"WinSta0\" + desktop; } PI pi; if (!CreateProcessW(null, new StringBuilder(cmd), IntPtr.Zero, IntPtr.Zero, true, 0x08000000, IntPtr.Zero, null, ref si, out pi)) return -1; WaitForSingleObject(pi.process, 0xFFFFFFFF); uint code; GetExitCodeProcess(pi.process, out code); return (int)code; } }"
set "PQPNAVI_SELF=%SELF%"
set "SUPERVISOR_LOG=%STATE%\supervisor.log"
if exist "%SUPERVISOR_LOG%" del /f /q "%SUPERVISOR_LOG%"
if /i "%ENGINE%"=="leila" if not defined DRY_RUN echo Leila's window opens: press PLAY there. The files go back once Leila and its game have closed.
pwsh -NoProfile -NonInteractive -Command "Add-Type -TypeDefinition $env:PQPNAVI_LAUNCH_CS; $q = [char]34; exit [PqpLaunch]::Run($q + $env:ComSpec + $q + ' /d /c ' + $q + $q + $env:PQPNAVI_SELF + $q + ' __supervise >' + $q + $env:SUPERVISOR_LOG + $q + ' 2>&1' + $q, [string]$env:GAME_DESKTOP)"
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
if /i "%MODE%"=="collect" if not exist "%HOST_DIR%\xinput1_4.dll" goto apply_failed
if /i not "%MODE%"=="collect" if not exist "%TEST_SOURCE%\xinput1_4.dll" if exist "%INSTALLED%" (
    copy /y "%INSTALLED%" "%HOST_DIR%\xinput1_4.dll" >nul || goto apply_failed
)
if exist "%HOST_DIR%\PqpNavi.log" del /f /q "%HOST_DIR%\PqpNavi.log"
if exist "%HOST_DIR%\PqpNavi.log" (
    echo Could not remove the previous host log; this run was not launched.
    goto apply_failed
)

if /i "%MODE%"=="collect" (
    set "LEONIDA_PIPELINE_BOOK="
    set "VICTORY_PIPELINE_BOOK="
    set "DARNER_PIPELINE_BOOK="
    set "%COLLECT_BOOK_ENV%=1"
    if /i "%ENGINE%"=="mandy" set "LEONIDA_CACHE_DIR=%COLLECT_CACHE_DIR%"
    if /i "%ENGINE%"=="foxhound" set "VICTORY_CACHE_DIR=%COLLECT_CACHE_DIR%"
    if /i "%ENGINE%"=="darner" (
        set "DARNER_HOME=%ENGINE_DIR%"
        set "DARNER_CACHE_DIR=%COLLECT_CACHE_DIR%"
        pwsh -NoProfile -NonInteractive -Command "$ErrorActionPreference = 'Stop'; $path = Join-Path $env:ENGINE_DIR 'darner-settings.txt'; $lines = @(if (Test-Path -LiteralPath $path) { [IO.File]::ReadAllLines($path) -notmatch '^\s*DARNER_CONTROLS\s*=' }); [IO.File]::WriteAllLines($path, [string[]]($lines + 'DARNER_CONTROLS=gamepad'))" || goto apply_failed
    )
    call :collect_snapshot before
    call :collect_start_watch || goto apply_failed
)

set "RUN_RC=0"
if defined DRY_RUN goto ran
call :play_%ENGINE%

:ran
call :wait_game
if errorlevel 1 (
    if /i "%MODE%"=="collect" call :collect_stop_watch
    exit /b 1
)
if /i "%MODE%"=="collect" call :collect_snapshot after
if /i "%MODE%"=="collect" call :collect_stop_watch
set "COLLECT_PASS="
if /i "%MODE%"=="collect" if exist "%HOST_DIR%\PqpNavi.log" (
    findstr /b /c:"PIPELINE SWEEP complete: PASS" "%HOST_DIR%\PqpNavi.log" >nul
    if not errorlevel 1 set "COLLECT_PASS=1"
)
call :restore
if errorlevel 1 exit /b 1
if /i "%MODE%"=="collect" call :collect_summary
if /i "%MODE%"=="collect" if not defined COLLECT_PASS (
    echo Pipeline collection failed: this run had no PIPELINE SWEEP complete: PASS marker.
    exit /b 1
)
exit /b %RUN_RC%

rem A batch file waits for Foxhound.exe, which prepares shaders and pipelines and then starts victory.exe;
rem :wait_game waits for whichever of them outlives it.
:play_foxhound
pushd "%GAME_DIR%"
"%LAUNCHER%" --play --game "%GAME_DIR%"
set "RUN_RC=%ERRORLEVEL%"
popd
exit /b 0

rem Mandy's own start; the script returns when the game ends. Its data folder is named, so it is the one backed up. A
rem test drive keeps the Series X profile the user plays, so the pipelines it records are the ones play uses, at a
rem fixed 1080-line render height and without frame generation: the profile's default output with frame generation
rem took 29-34 GB of a 32 GB PC before the card was removed.
:play_mandy
powershell -NoProfile -ExecutionPolicy Bypass -File "%LAUNCHER%" -Game "%GAME_DIR%" -Data "%MANDY_DATA%" -Resolution 1080 -NoFrameGen %PQPNAVI_MANDY_ARGS%
set "RUN_RC=%ERRORLEVEL%"
exit /b 0

:play_darner
set "DARNER_HOME=%ENGINE_DIR%"
"%LAUNCHER%" play "%GAME_DIR%\game_scarlett_master.exe"
set "RUN_RC=%ERRORLEVEL%"
exit /b 0

rem Leila starts the game only from PLAY in its window; :wait_game waits for the window and the game to close.
:play_leila
"%LAUNCHER%"
set "RUN_RC=%ERRORLEVEL%"
exit /b 0

:collect_check
if not defined COLLECT_BOOK_ENV (
    echo Pipeline collect supports mandy, foxhound or darner, not %ENGINE%.
    exit /b 1
)
if not exist "%RUNNER_DIR%\PqpNavi-collect.ps1" (
    echo Missing "%RUNNER_DIR%\PqpNavi-collect.ps1".
    exit /b 1
)
pwsh -NoProfile -NonInteractive -File "%RUNNER_DIR%\PqpNavi-collect.ps1" validate -StopsIni "%STOPS_INI%"
if errorlevel 1 exit /b 1
if not exist "%TEST_SOURCE%\xinput1_4.dll" (
    echo Collect requires a staged xinput1_4.dll; the installed-DLL fallback is disabled.
    exit /b 1
)
pwsh -NoProfile -NonInteractive -File "%RUNNER_DIR%\PqpNavi-collect.ps1" dll -Path "%TEST_SOURCE%\xinput1_4.dll"
if errorlevel 1 exit /b 1
if /i "%ENGINE%"=="foxhound" (
    set "COLLECT_CACHE_DIR="
    for /f "usebackq delims=" %%I in (`pwsh -NoProfile -NonInteractive -File "%RUNNER_DIR%\PqpNavi-collect.ps1" foxhound-cache`) do set "COLLECT_CACHE_DIR=%%I"
    if not defined COLLECT_CACHE_DIR exit /b 1
)
exit /b 0

:collect_plan
if not exist "%LAUNCHER%" (
    echo Missing "%LAUNCHER%": the %ENGINE% engine goes in "%ENGINE_DIR%".
    exit /b 1
)
if not exist "%GAME_DIR%\libHttpClient.GDK.orig.dll" (
    echo PqpNavi is not installed in "%GAME_DIR%": run gta6-install install "%GAME_DIR%" first.
    exit /b 1
)
echo Collect dry-run: no game, save, setting, host or cache files were changed.
echo Engine: %ENGINE%
echo Stops: %STOPS_INI%
echo Booking: %COLLECT_BOOK_ENV%=1
echo Cache: %COLLECT_CACHE_DIR%
echo Connector: %TEST_SOURCE%\xinput1_4.dll
echo Connector guard: x86_64 with the pipeline sweep marker.
echo Completion guard: this run must log PIPELINE SWEEP complete: PASS.
echo Close: graceful only after a completion marker; manual close if needed.
if defined GAME_DESKTOP (echo Desktop: hidden %GAME_DESKTOP%) else (echo Desktop: visible)
echo PSO flush: unobserved.
exit /b 0

:collect_stage_source
set "COLLECT_SOURCE=%STATE%\collect-files\%RANDOM%%RANDOM%"
if exist "%COLLECT_SOURCE%" (
    echo Could not allocate a collection staging folder.
    exit /b 1
)
md "%COLLECT_SOURCE%" || goto collect_stage_failed
for %%F in (xinput1_4.dll PqpNavi.ini) do if exist "%TEST_SOURCE%\%%F" (
    copy /y "%TEST_SOURCE%\%%F" "%COLLECT_SOURCE%\%%F" >nul || goto collect_stage_failed
)
copy /y "%STOPS_INI%" "%COLLECT_SOURCE%\PqpNavi.test.ini" >nul || goto collect_stage_failed
set "TEST_SOURCE=%COLLECT_SOURCE%"
exit /b 0

:collect_stage_failed
if exist "%COLLECT_SOURCE%" rd /s /q "%COLLECT_SOURCE%"
echo Could not stage the collection stops.
exit /b 1

:collect_snapshot
pwsh -NoProfile -NonInteractive -File "%RUNNER_DIR%\PqpNavi-collect.ps1" snapshot -CacheDir "%COLLECT_CACHE_DIR%" > "%STATE%\collect-%~1.txt"
if errorlevel 1 (
    echo Could not read the %ENGINE% pipeline cache counts; continuing without them.
    > "%STATE%\collect-%~1.txt" echo known=unavailable used=unavailable unix_ms=0
)
exit /b 0

:collect_start_watch
set "PQPNAVI_COLLECT_HELPER=%RUNNER_DIR%\PqpNavi-collect.ps1"
set "PQPNAVI_COLLECT_LOG=%HOST_DIR%\PqpNavi.log"
set "PQPNAVI_COLLECT_PENDING=%PENDING%"
set "PQPNAVI_COLLECT_TOKEN=%PQPNAVI_TEST_RUN%"
set "PQPNAVI_COLLECT_PROCS=%PROCS%"
set "PQPNAVI_COLLECT_PROC_DIRS=%PROC_DIRS%"
set "PQPNAVI_COLLECT_RESULT=%STATE%\collect-close.log"
set "PQPNAVI_COLLECT_STOP=%STATE%\collect-watch.stop"
set "PQPNAVI_COLLECT_PID=%STATE%\collect-watch.pid"
del /f /q "%PQPNAVI_COLLECT_RESULT%" "%PQPNAVI_COLLECT_STOP%" "%PQPNAVI_COLLECT_PID%" >nul 2>&1
pwsh -NoProfile -NonInteractive -Command "$pwsh = (Get-Process -Id $PID).Path; $filter = 'ProcessId=' + $PID; $env:PQPNAVI_COLLECT_ROOT_PID = [string](Get-CimInstance Win32_Process -Filter $filter).ParentProcessId; $q = [char]34; $args = '-NoProfile -NonInteractive -File ' + $q + $env:PQPNAVI_COLLECT_HELPER + $q + ' watch'; $p = Start-Process -FilePath $pwsh -ArgumentList $args -WindowStyle Hidden -PassThru; [IO.File]::WriteAllText($env:PQPNAVI_COLLECT_PID, $p.Id.ToString())"
if errorlevel 1 exit /b 1
if not exist "%PQPNAVI_COLLECT_PID%" exit /b 1
exit /b 0

:collect_stop_watch
if not exist "%PQPNAVI_COLLECT_PID%" exit /b 0
echo stop>"%PQPNAVI_COLLECT_STOP%"
pwsh -NoProfile -NonInteractive -Command "$id = 0; if (-not [int]::TryParse((Get-Content -Raw $env:PQPNAVI_COLLECT_PID), [ref]$id)) { exit 0 }; $p = Get-Process -Id $id -ErrorAction SilentlyContinue; if ($p -and -not $p.WaitForExit(5000)) { Write-Output 'Collection watcher did not stop; stopping the watcher only.'; Stop-Process -Id $id -Force -ErrorAction SilentlyContinue }"
del /f /q "%PQPNAVI_COLLECT_PID%" "%PQPNAVI_COLLECT_STOP%" >nul 2>&1
exit /b 0

:collect_summary
pwsh -NoProfile -NonInteractive -File "%RUNNER_DIR%\PqpNavi-collect.ps1" summarize -Before "%STATE%\collect-before.txt" -After "%STATE%\collect-after.txt" -Engine "%ENGINE%" -CacheDir "%COLLECT_CACHE_DIR%" -CloseLog "%STATE%\collect-close.log" > "%STATE%\collect-summary.txt"
if errorlevel 1 (
    echo Could not write the pipeline collection summary.
    exit /b 0
)
type "%STATE%\collect-summary.txt"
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

rem This PC cannot hold GTA IV and GTA 6 at once: a run waits while GTA IV runs, holding the lock.
:wait_gtaiv
pwsh -NoProfile -NonInteractive -Command "$said = $false; while (Get-Process -Name GTAIV, LaunchGTAIV -ErrorAction SilentlyContinue) { if (-not $said) { 'GTA IV is running; this run starts once it has closed.'; $said = $true }; Start-Sleep -Seconds 5 }"
exit /b 0

rem Waits while one of the engine's processes runs from one of its folders; another install's do not count. One whose
rem path cannot be read any more (a process being torn down still holds its files) counts until it is gone.
:wait_game
pwsh -NoProfile -NonInteractive -Command "$d = $env:PROC_DIRS -split '\|' | ForEach-Object { [IO.Path]::GetFullPath($_).TrimEnd('\') + '\' }; $n = $env:PROCS -split ' '; $said = ''; while (@(Get-CimInstance Win32_Process -ErrorAction Stop | Where-Object { $p = $_.ExecutablePath; $n -contains $_.Name -and (-not $p -or @($d | Where-Object { $p.StartsWith($_, [StringComparison]::OrdinalIgnoreCase) }).Count) }).Count) { if ($env:PQPNAVI_COLLECT_RESULT -and (Test-Path -LiteralPath $env:PQPNAVI_COLLECT_RESULT)) { $text = (Get-Content -LiteralPath $env:PQPNAVI_COLLECT_RESULT -Raw -ErrorAction SilentlyContinue).Trim(); if ($text -match '^(error:|manual-close-required:)' -and $text -ne $said) { $text; $said = $text } }; Start-Sleep -Seconds 2 }" || (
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
if defined COLLECT_SOURCE if exist "%COLLECT_SOURCE%" rd /s /q "%COLLECT_SOURCE%"
exit /b 0

rem Before a recovery puts an earlier run's files back, keeps the settings and saves as they are now. A normal
rem launch may have changed either since the interrupted run.
:keep_current
if not defined KEEP_CURRENT exit /b 0
set "STAMP="
for /f "usebackq delims=" %%T in (`pwsh -NoProfile -NonInteractive -Command "Get-Date -Format yyyyMMdd-HHmmss"`) do set "STAMP=%%T"
if not defined STAMP exit /b 1
set "KEPT_SETTINGS=%STATE%\kept-settings\%STAMP%"
set "KEPT_SAVES=%STATE%\kept-saves\%STAMP%"
set "KEPT_ANY="
if defined SETTINGS for %%F in (%SETTINGS%) do call :keep_current_one "%%~F" || exit /b 1
if exist "%SAVES%\" (
    robocopy "%SAVES%" "%KEPT_SAVES%" /E /COPY:DAT /DCOPY:DAT /R:2 /W:1 /NFL /NDL /NJH /NJS /NP >nul
    if errorlevel 8 exit /b 1
    set "KEPT_ANY=1"
)
if not defined KEPT_ANY exit /b 0
echo Recovering an earlier test run: current settings and saves are kept under "%STATE%\kept-settings" and "%STATE%\kept-saves".
exit /b 0

:keep_current_one
if not exist "%~1" exit /b 0
if not exist "%KEPT_SETTINGS%" md "%KEPT_SETTINGS%" >nul 2>&1
copy /y "%~1" "%KEPT_SETTINGS%\%~nx1" >nul || exit /b 1
set "KEPT_ANY=1"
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
