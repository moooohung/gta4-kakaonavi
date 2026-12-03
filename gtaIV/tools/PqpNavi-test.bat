@echo off
setlocal EnableExtensions
rem Runs GTA IV once with PqpNavi's test settings and then puts the user's own files back, whichever way the
rem game ends. If an earlier run never got to put them back, they go back before anything else.
rem The game runs behind the user's windows: pqpnavi-test-launch.exe starts it minimized without activation and
rem logs every foreground change to _pqpnavi-test\last-focus.log, PqpNavi keeps every game window from becoming
rem active from load to exit, FusionFix keeps it running without focus (BlockOnLostFocus = 0), and the test
rem settings make PqpNavi speak without focus. (A separate Windows desktop is no option: D3D9 fails there with
rem DD3D30.) It waits while a GTA 6 engine (Mandy, Foxhound or Leila) runs, since the two games do not fit in
rem memory together.
rem Copy it and pqpnavi-test-launch.exe next to GTAIV.exe.
rem   PqpNavi-test.bat           run with _pqpnavi-test\PqpNavi.test.ini
rem   PqpNavi-test.bat restore   only put back what an interrupted run left
set "GAME_DIR=%~dp0"
if defined PQPNAVI_GTAIV_GAME_DIR set "GAME_DIR=%PQPNAVI_GTAIV_GAME_DIR%\"
cd /d "%GAME_DIR%" || exit /b 1
set "STATE=%GAME_DIR%_pqpnavi-test"
set "BACKUP=%STATE%\backup"
set "PENDING=%STATE%\pending"
set "TEST_INI=%STATE%\PqpNavi.test.ini"
if defined PQPNAVI_GTAIV_TEST_INI set "TEST_INI=%PQPNAVI_GTAIV_TEST_INI%"
rem The test settings, and the files the game and its mods rewrite on every run.
set "FILES=commandline.txt plugins\GTAIV.EFLC.FusionFix.cfg plugins\PqpNavi.ini plugins\PqpNavi.test.ini plugins\PqpNavi.log"
set "FILES=%FILES% AdvancedHookInit.log KoreanPatch.log ScriptHook.log plugins\AdvancedHookInit.log plugins\ScriptHookDotNet.log"
set "FILES=%FILES% plugins\AudioMap.ini plugins\GTA_IV_DualSense.ini"
set "REMIX=d3d9.dll a_gta4-rtx.asi update\1__remix_fixes.img update\1__remix_light_tweaks.img"
set "ENGINES=leonida.exe leonida_sm.exe victory.exe Foxhound.exe Leila.exe darner.exe game_scarlett_master.exe"
set "LAUNCHER=%~dp0pqpnavi-test-launch.exe"

rem One test run on this PC at a time, of either game: the lock file stays open for writing while a run lasts, from
rem the check for GTA 6 engines to the end of the run, and no second launcher can open it. gtaVI\tools\PqpNavi-test.bat
rem uses the same file, and pqpnavi-test-launch.exe starts the game only while it is held. The game inherits the
rem handle, so a launcher killed mid-run keeps the lock until the game exits.
if not exist "%STATE%" md "%STATE%"
set "LOCK_DIR=%ProgramData%\PqpNavi"
if not exist "%LOCK_DIR%" md "%LOCK_DIR%"
set "LOCKED="
2>nul (
    9>"%LOCK_DIR%\test-run.lock" (
        set "LOCKED=1"
        set "PQPNAVI_GTAIV_RUN=1"
        call :main %*
    )
)
set "RC=%ERRORLEVEL%"
if not defined LOCKED (
    echo Another PqpNavi test run, of GTA IV or GTA 6, is in progress; nothing was changed.
    exit /b 2
)
exit /b %RC%

:main
call :wait_game
if exist "%PENDING%" (
    call :restore || exit /b 1
)
if /i "%~1"=="restore" exit /b 0
if not exist "%LAUNCHER%" (
    echo Missing "%LAUNCHER%". Build it and copy it next to this file first.
    exit /b 1
)
if not exist "%TEST_INI%" (
    echo Missing "%TEST_INI%".
    exit /b 1
)
call :wait_engines

rem Everything is backed up before the pending mark, and nothing changes before it.
if exist "%BACKUP%" rd /s /q "%BACKUP%"
if exist "%BACKUP%" goto backup_failed
md "%BACKUP%\plugins" || goto backup_failed
type nul > "%BACKUP%\absent.txt" || goto backup_failed
type nul > "%BACKUP%\remix.txt" || goto backup_failed
for %%F in (%FILES%) do (
    if exist "%%F" (copy /y "%%F" "%BACKUP%\%%F" >nul || goto backup_failed) else (>>"%BACKUP%\absent.txt" echo %%F)
)
for %%F in (%REMIX%) do if exist "%%F" >>"%BACKUP%\remix.txt" echo %%F
type nul > "%PENDING%" || goto backup_failed

rem Lowest graphics, FusionFix straight into the game and running without focus, RTX Remix off, the test series
rem in the background, a fresh log.
powershell -NoProfile -ExecutionPolicy Bypass -Command ^
  "$ErrorActionPreference='Stop'; $c='commandline.txt'; $t=[IO.File]::ReadAllText($c); if($t.Length -and -not $t.EndsWith([string][char]10)){ $t+=[Environment]::NewLine };" ^
  "$t+=(('-renderquality 0','-shadowdensity 0','-texturequality 0','-viewdistance 1','-detailquality 0') -join [Environment]::NewLine)+[Environment]::NewLine; [IO.File]::WriteAllText($c,$t);" ^
  "$f='plugins\GTAIV.EFLC.FusionFix.cfg'; $t=[IO.File]::ReadAllText($f); $t=$t -replace '(?m)^SkipMenu = \d','SkipMenu = 1' -replace '(?m)^SkipIntro = \d','SkipIntro = 1' -replace '(?m)^BlockOnLostFocus = \d','BlockOnLostFocus = 0'; [IO.File]::WriteAllText($f,$t)" || goto apply_failed
for /f "usebackq delims=" %%F in ("%BACKUP%\remix.txt") do ren "%%F" "%%~nxF.REMIX_OFF" || goto apply_failed
copy /y "%TEST_INI%" "plugins\PqpNavi.test.ini" >nul || goto apply_failed
(echo.& echo background=1)>>"plugins\PqpNavi.test.ini" || goto apply_failed
if exist "plugins\PqpNavi.log" del "plugins\PqpNavi.log"

"%LAUNCHER%"
set "RUN_RC=%ERRORLEVEL%"
call :wait_game
call :restore || exit /b 1
exit /b %RUN_RC%

:backup_failed
echo Could not back up the current files; nothing was changed.
exit /b 1

:apply_failed
echo Could not apply the test settings; putting the previous files back.
call :restore
exit /b 1

:wait_game
tasklist /fi "imagename eq GTAIV.exe" /nh 2>nul | find /i "GTAIV.exe" >nul || exit /b 0
ping -n 3 127.0.0.1 >nul
goto wait_game

:wait_engines
set "ENGINE_UP="
for %%E in (%ENGINES%) do tasklist /fi "imagename eq %%E" /nh 2>nul | find /i "%%E" >nul && set "ENGINE_UP=%%E"
if not defined ENGINE_UP exit /b 0
if not defined ENGINE_TOLD echo Waiting for %ENGINE_UP% to exit before starting GTA IV.
set "ENGINE_TOLD=1"
ping -n 11 127.0.0.1 >nul
goto wait_engines

:restore
set "FAILED="
if exist "plugins\PqpNavi.log" copy /y "plugins\PqpNavi.log" "%STATE%\last-run.log" >nul
for /f "usebackq delims=" %%F in ("%BACKUP%\remix.txt") do if exist "%%F.REMIX_OFF" ren "%%F.REMIX_OFF" "%%~nxF" || set "FAILED=1"
for %%F in (%FILES%) do (
    if exist "%BACKUP%\%%F" (copy /y "%BACKUP%\%%F" "%%F" >nul || set "FAILED=1") else (if exist "%%F" del "%%F")
    if not exist "%BACKUP%\%%F" if exist "%%F" set "FAILED=1"
)
if defined FAILED (
    echo Could not put every previous file back; the test settings stay marked pending and the next launch retries.
    exit /b 1
)
del "%PENDING%"
if exist "%PENDING%" (
    echo Restored the previous files but could not clear the pending mark: %PENDING%
    exit /b 1
)
exit /b 0
