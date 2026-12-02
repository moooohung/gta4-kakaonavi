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
    set "MODE=%~3"
)
rem Runs GTA 6 once with PqpNavi's test settings and then puts the user's own files back, whichever way the game
rem ends. The game starts the way Foxhound's README says (Foxhound.exe --play): the saved launcher.ini settings and
rem the shader and pipeline caches built with them. The title's saves and storage (%LOCALAPPDATA%\victory\data, the
rem story progress among them) are mirrored first and mirrored back afterwards, so a test drive changes no save. If an
rem earlier run never got to put the files back, they go back before anything else; the saves as they are then (a
rem normal launch may have saved since) are first copied to _pqpnavi-test\kept-saves\<date-time>, so no save is lost.
rem The test files are applied, the game run and the files put back by a supervisor this launcher starts without a
rem window (its output goes to _pqpnavi-test\supervisor.log, shown here when it ends), so closing or killing this
rem launcher still restores them when the game exits. The supervisor inherits the lock, and the game gets this run's
rem token (PQPNAVI_TEST_RUN, also in the pending mark): PqpNavi turns its test behaviour on only when the two match,
rem so test files left behind do nothing in a normal launch.
rem   PqpNavi-test.bat           run with _pqpnavi-test\PqpNavi.test.ini (requires it unless dry-run)
rem   PqpNavi-test.bat dry-run   back up, apply and restore the files without starting the game
rem   PqpNavi-test.bat restore   only put back what an interrupted run left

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
if not exist "%GAME_DIR%\victory.exe" (
    echo Missing "%GAME_DIR%\victory.exe".
    exit /b 1
)
if not exist "%GAME_DIR%\Foxhound.exe" (
    echo Missing "%GAME_DIR%\Foxhound.exe".
    exit /b 1
)

set "STATE=%GAME_DIR%\_pqpnavi-test"
set "BACKUP=%STATE%\backup"
set "PENDING=%STATE%\pending"

set "GAME_FILES=xinput1_4.dll winmm.dll PqpNavi6.dll PqpNavi.ini PqpNavi.test.ini PqpNavi.log"
set "FOXHOUND_DIR=%LOCALAPPDATA%\foxhound"
set "TITLE_DATA_DIR=%LOCALAPPDATA%\victory"

if "%~1"=="__supervise" goto supervise

rem One launcher at a time: the lock file stays open for writing while a run lasts, and no second launcher can
rem open it. Child processes inherit the handle, so a launcher killed mid-run keeps the lock until exit.
if not exist "%STATE%" md "%STATE%"
set "LOCKED="
2>nul (
    9>"%STATE%\lock" (
        set "LOCKED=1"
        call :main %MODE%
    )
)
set "RC=%ERRORLEVEL%"
if not defined LOCKED (
    echo Another PqpNavi GTA 6 test run is in progress; nothing was changed.
    exit /b 2
)
exit /b %RC%

:main
forfiles /p "%TEMP%" /m PqpNavi-test-*.bat /d -1 /c "cmd /d /c del /f /q @path" >nul 2>&1
call :wait_game || exit /b 1
if exist "%PENDING%" (
    set "KEEP_CURRENT=1"
    call :restore || exit /b 1
    set "KEEP_CURRENT="
)
if /i "%~1"=="restore" exit /b 0

set "DRY_RUN="
if /i "%~1"=="dry-run" set "DRY_RUN=1"
if not defined DRY_RUN if not exist "%STATE%\PqpNavi.test.ini" (
    echo Missing "%STATE%\PqpNavi.test.ini".
    exit /b 1
)

rem Everything is backed up before the pending mark, and nothing changes before it.
if exist "%BACKUP%" rd /s /q "%BACKUP%"
if exist "%BACKUP%" goto backup_failed
md "%BACKUP%\game" || goto backup_failed
md "%BACKUP%\foxhound" || goto backup_failed
md "%BACKUP%\victory" || goto backup_failed
type nul > "%BACKUP%\absent_game.txt" || goto backup_failed
type nul > "%BACKUP%\absent_local.txt" || goto backup_failed

for %%F in (%GAME_FILES%) do (
    if exist "%GAME_DIR%\%%F" (
        copy /y "%GAME_DIR%\%%F" "%BACKUP%\game\%%F" >nul || goto backup_failed
    ) else (
        >>"%BACKUP%\absent_game.txt" echo %%F
    )
)

call :backup_one "%FOXHOUND_DIR%\launcher.ini" "%BACKUP%\foxhound\launcher.ini" || goto backup_failed
call :backup_one "%FOXHOUND_DIR%\controls.txt" "%BACKUP%\foxhound\controls.txt" || goto backup_failed
call :backup_one "%TITLE_DATA_DIR%\victory-settings.txt" "%BACKUP%\victory\victory-settings.txt" || goto backup_failed
if exist "%TITLE_DATA_DIR%\data\" (
    robocopy "%TITLE_DATA_DIR%\data" "%BACKUP%\victory-data" /MIR /COPY:DAT /DCOPY:DAT /R:2 /W:1 /NFL /NDL /NJH /NJS /NP >nul
    if errorlevel 8 goto backup_failed
) else (
    type nul > "%BACKUP%\victory-data-absent" || goto backup_failed
)

set "PQPNAVI_TEST_RUN=%RANDOM%%RANDOM%-%RANDOM%%RANDOM%-%RANDOM%%RANDOM%"
(echo %PQPNAVI_TEST_RUN%)>"%PENDING%" || goto backup_failed

rem The supervisor runs with no window and no tie to this console (CreateNoWindow), and inherits this launcher's
rem handles, the lock among them (.NET starts it with handle inheritance on).
set "PQPNAVI_SELF=%SELF%"
set "SUPERVISOR_LOG=%STATE%\supervisor.log"
if exist "%SUPERVISOR_LOG%" del /f /q "%SUPERVISOR_LOG%"
pwsh -NoProfile -NonInteractive -Command "$q = [char]34; $si = [Diagnostics.ProcessStartInfo]::new($env:ComSpec, '/d /c ' + $q + $q + $env:PQPNAVI_SELF + $q + ' __supervise >' + $q + $env:SUPERVISOR_LOG + $q + ' 2>&1' + $q); $si.UseShellExecute = $false; $si.CreateNoWindow = $true; $p = [Diagnostics.Process]::Start($si); $p.WaitForExit(); exit $p.ExitCode"
set "RC=%ERRORLEVEL%"
if exist "%SUPERVISOR_LOG%" type "%SUPERVISOR_LOG%"
exit /b %RC%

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

rem Apply test files / staged DLLs if present in _pqpnavi-test, and wipe stale PqpNavi.log.
for %%F in (xinput1_4.dll winmm.dll PqpNavi6.dll PqpNavi.ini PqpNavi.test.ini) do (
    if exist "%STATE%\%%F" (
        copy /y "%STATE%\%%F" "%GAME_DIR%\%%F" >nul || goto apply_failed
    )
)
if exist "%GAME_DIR%\PqpNavi.log" del "%GAME_DIR%\PqpNavi.log"

set "RUN_RC=0"
if defined DRY_RUN goto ran

rem A batch file waits for Foxhound.exe, which prepares shaders and pipelines and then starts victory.exe;
rem :wait_game below waits for whichever of them outlives it.
pushd "%GAME_DIR%"
"%GAME_DIR%\Foxhound.exe" --play --game "%GAME_DIR%"
set "RUN_RC=%ERRORLEVEL%"
popd

:ran
call :wait_game || exit /b 1
call :restore || exit /b 1
exit /b %RUN_RC%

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

rem Waits while a Foxhound.exe or victory.exe of this game folder runs; another install's do not count. One whose path
rem cannot be read any more (a process being torn down still holds its files) counts until it is gone.
:wait_game
pwsh -NoProfile -NonInteractive -Command "$d = [IO.Path]::GetFullPath($env:GAME_DIR).TrimEnd('\') + '\'; while (@(Get-CimInstance Win32_Process -Filter 'name=''victory.exe'' or name=''Foxhound.exe''' -ErrorAction Stop | Where-Object { -not $_.ExecutablePath -or $_.ExecutablePath.StartsWith($d, [StringComparison]::OrdinalIgnoreCase) }).Count) { Start-Sleep -Seconds 2 }" || (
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
if exist "%GAME_DIR%\PqpNavi.log" copy /y "%GAME_DIR%\PqpNavi.log" "%STATE%\last-run.log" >nul

for %%F in (%GAME_FILES%) do (
    if exist "%BACKUP%\game\%%F" (
        copy /y "%BACKUP%\game\%%F" "%GAME_DIR%\%%F" >nul || set "FAILED=1"
    ) else (
        if exist "%GAME_DIR%\%%F" del /f /q "%GAME_DIR%\%%F" >nul 2>&1
        if exist "%GAME_DIR%\%%F" set "FAILED=1"
    )
)

call :restore_one "%FOXHOUND_DIR%\launcher.ini" "%BACKUP%\foxhound\launcher.ini"
call :restore_one "%FOXHOUND_DIR%\controls.txt" "%BACKUP%\foxhound\controls.txt"
call :restore_one "%TITLE_DATA_DIR%\victory-settings.txt" "%BACKUP%\victory\victory-settings.txt"
if exist "%BACKUP%\victory-data\" (
    robocopy "%BACKUP%\victory-data" "%TITLE_DATA_DIR%\data" /MIR /COPY:DAT /DCOPY:DAT /R:2 /W:1 /NFL /NDL /NJH /NJS /NP >nul
    if errorlevel 8 set "FAILED=1"
    rem The mirror changes files inside folders it keeps, which moves those folders' times; this puts them back.
    robocopy "%BACKUP%\victory-data" "%TITLE_DATA_DIR%\data" /E /DCOPY:T /XF * /R:2 /W:1 /NFL /NDL /NJH /NJS /NP >nul
    if errorlevel 8 set "FAILED=1"
) else if exist "%BACKUP%\victory-data-absent" (
    if exist "%TITLE_DATA_DIR%\data\" rd /s /q "%TITLE_DATA_DIR%\data"
    if exist "%TITLE_DATA_DIR%\data\" set "FAILED=1"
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
if not exist "%TITLE_DATA_DIR%\data\" exit /b 0
set "STAMP="
for /f "usebackq delims=" %%T in (`pwsh -NoProfile -NonInteractive -Command "Get-Date -Format yyyyMMdd-HHmmss"`) do set "STAMP=%%T"
if not defined STAMP exit /b 1
set "KEPT=%STATE%\kept-saves\%STAMP%"
robocopy "%TITLE_DATA_DIR%\data" "%KEPT%" /E /COPY:DAT /DCOPY:DAT /R:2 /W:1 /NFL /NDL /NJH /NJS /NP >nul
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
