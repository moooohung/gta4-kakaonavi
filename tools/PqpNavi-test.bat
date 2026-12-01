@echo off
setlocal EnableExtensions
rem Runs GTA 6 (via victory.exe) once with PqpNavi's test settings and then puts the user's own files back,
rem whichever way the game ends. If an earlier run never got to put them back, they go back before anything else.
rem   PqpNavi-test.bat           run with _pqpnavi-test\PqpNavi.test.ini (requires it unless dry-run)
rem   PqpNavi-test.bat dry-run   bind title via victory.exe without --execute, then restore
rem   PqpNavi-test.bat restore   only put back what an interrupted run left

if defined PQPNAVI_GAME_DIR (
    set "GAME_DIR=%PQPNAVI_GAME_DIR%"
) else if exist "%~dp0game_scarlett_master.exe" (
    set "GAME_DIR=%~dp0"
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

set "STATE=%GAME_DIR%\_pqpnavi-test"
set "BACKUP=%STATE%\backup"
set "PENDING=%STATE%\pending"

set "GAME_FILES=xinput1_4.dll winmm.dll PqpNavi6.dll PqpNavi.ini PqpNavi.test.ini PqpNavi.log"
set "FOXHOUND_DIR=%LOCALAPPDATA%\foxhound"
set "VICTORY_DIR=%LOCALAPPDATA%\victory"

rem One launcher at a time: the lock file stays open for writing while a run lasts, and no second launcher can
rem open it. Child processes inherit the handle, so a launcher killed mid-run keeps the lock until exit.
if not exist "%STATE%" md "%STATE%"
set "LOCKED="
2>nul (
    9>"%STATE%\lock" (
        set "LOCKED=1"
        call :main %*
    )
)
set "RC=%ERRORLEVEL%"
if not defined LOCKED (
    echo Another PqpNavi GTA 6 test run is in progress; nothing was changed.
    exit /b 2
)
exit /b %RC%

:main
call :wait_game
if exist "%PENDING%" (
    call :restore || exit /b 1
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
call :backup_one "%VICTORY_DIR%\victory-settings.txt" "%BACKUP%\victory\victory-settings.txt" || goto backup_failed

type nul > "%PENDING%" || goto backup_failed

rem Apply test files / staged DLLs if present in _pqpnavi-test, and wipe stale PqpNavi.log.
for %%F in (xinput1_4.dll winmm.dll PqpNavi6.dll PqpNavi.ini PqpNavi.test.ini) do (
    if exist "%STATE%\%%F" (
        copy /y "%STATE%\%%F" "%GAME_DIR%\%%F" >nul || goto apply_failed
    )
)
if exist "%GAME_DIR%\PqpNavi.log" del "%GAME_DIR%\PqpNavi.log"

rem Lightweight windowed launch environment matching the user's Foxhound configuration.
set "VICTORY_DISPLAY=window"
set "VICTORY_DLSS=1"
set "VICTORY_DLSS_MODE=performance"
set "VICTORY_FRAMEGEN=0"
set "VICTORY_GAME_DIR=%GAME_DIR%"
set "VICTORY_CONTROLS_FILE=%FOXHOUND_DIR%\controls.txt"
set "VICTORY_MENU_FILE=%VICTORY_DIR%\victory-settings.txt"
if exist "%GAME_DIR%\streamline-sdk-v2.14.16\bin\x64\sl.interposer.dll" (
    set "VICTORY_STREAMLINE_DIR=%GAME_DIR%\streamline-sdk-v2.14.16\bin\x64"
)
set "VICTORY_AMBIENT=0.8"
set "VICTORY_AMBIENT_AIR=1.5"
set "VICTORY_CARD_BUFFERS_MIN_KB=64"
set "VICTORY_CARD_REHASH_RUNS=1"
set "VICTORY_CARD_STEPS=2"
set "VICTORY_EARLY_DEPTH=1"
set "VICTORY_HEAP_SYNC_AT_SUBMIT=1"
set "VICTORY_HEAP_SYNC_FIRST=1"
set "VICTORY_HELPER_PRIORITY=1"
set "VICTORY_INDIRECT_BATCH=2"
set "VICTORY_INDIRECT_WINDOW=1"
set "VICTORY_JOIN_COPIES=1"
set "VICTORY_JOIN_PARTS=8"
set "VICTORY_LEAVE_OUT=02384a60fda6f2d0,731a39171b568298"
set "VICTORY_LEVELS_ON_DEMAND=0"
set "VICTORY_MAP_THREADS=1"
set "VICTORY_PASSES_HOT=1"
set "VICTORY_PIPELINE_BOOK=1"
set "VICTORY_POOL_SMALL=0"
set "VICTORY_PRELUDE_UPLOADS=1"
set "VICTORY_QUEUE_HOST_TEXTURES=0"
set "VICTORY_RELAY=2"
set "VICTORY_RELAY_COPY=1"
set "VICTORY_RIPE_BLOCKS=0"
set "VICTORY_SHOW_AFTER=1"
set "VICTORY_SHOW_NEW_LATER=1"
set "VICTORY_SOFT_VIEWS=copies"
set "VICTORY_SPANS_QUICK=1"
set "VICTORY_SUBMIT_SPLIT=1"
set "VICTORY_SYNC_FINE=1"
set "VICTORY_SYNC_IN_PLACE=1"
set "VICTORY_TABLED_REREAD=1"
set "VICTORY_TEXSPK_PASS_MS=8"
set "VICTORY_TEXTURE_CATCHUP=0"
set "VICTORY_TEXTURE_NO_WAIT=1"
set "VICTORY_TEXTURE_POOL=1"
set "VICTORY_TEXTURE_STAGE_MS=16"
set "VICTORY_THIN=1"
set "VICTORY_UPLOAD_AHEAD=1"
set "VICTORY_VRAM_BUDGET_MB=24576"
set "VICTORY_WC_NO_BACK=1"
set "VICTORY_WC_NO_BACK_MIN_KB=1024"
set "VICTORY_WIDE_BACK=1"

pushd "%GAME_DIR%"
if defined DRY_RUN (
    "%GAME_DIR%\victory.exe" run --console series-x "%GAME_DIR%\game_scarlett_master.exe"
) else (
    "%GAME_DIR%\victory.exe" run --execute --console series-x "%GAME_DIR%\game_scarlett_master.exe"
)
set "RUN_RC=%ERRORLEVEL%"
popd

call :wait_game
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

:wait_game
set "BUSY="
for /f "tokens=1" %%P in ('tasklist /fi "imagename eq victory.exe" /nh 2^>nul') do if /i "%%P"=="victory.exe" set "BUSY=1"
for /f "tokens=1" %%P in ('tasklist /fi "imagename eq Foxhound.exe" /nh 2^>nul') do if /i "%%P"=="Foxhound.exe" set "BUSY=1"
if defined BUSY (
    ping -n 3 127.0.0.1 >nul
    goto wait_game
)
exit /b 0

:restore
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
call :restore_one "%VICTORY_DIR%\victory-settings.txt" "%BACKUP%\victory\victory-settings.txt"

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
