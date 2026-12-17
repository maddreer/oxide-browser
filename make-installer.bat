@echo off
rem Builds dist\OxideBrowserSetup.exe in its own build folder (target\package),
rem so it works even while Oxide is open. Output goes to package.log.
cd /d "%~dp0"
set "PATH=%USERPROFILE%\.cargo\bin;%PATH%"
set "CARGO_TARGET_DIR=%~dp0target\package"
set "OXIDE_BROWSER_EXE=%~dp0target\package\release\oxide-browser.exe"
echo Building the Oxide Browser installer - this takes a few minutes...
echo Started %date% %time% > package.log
cargo build --release >> package.log 2>&1
if errorlevel 1 goto failed
cargo build --release -p oxide-setup >> package.log 2>&1
if errorlevel 1 goto failed
if not exist dist mkdir dist
copy /y "target\package\release\OxideBrowserSetup.exe" "dist\OxideBrowserSetup.exe" >> package.log
echo PACKAGE OK >> package.log
start "" explorer "%~dp0dist"
exit /b 0
:failed
echo PACKAGE FAILED >> package.log
echo Failed - see package.log
timeout /t 5 >nul
exit /b 1
