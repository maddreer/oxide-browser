@echo off
rem Builds Oxide Browser and its installer. Compiler output goes to build.log.
rem   target\release\oxide-browser.exe   the browser
rem   dist\OxideBrowserSetup.exe         the installer (share this one)
cd /d "%~dp0"
set "PATH=%USERPROFILE%\.cargo\bin;%PATH%"
echo Building Oxide Browser - the first build takes a few minutes...
echo Build started %date% %time% > build.log
cargo build --release >> build.log 2>&1
if errorlevel 1 goto failed
echo Building the installer...
cargo build --release -p oxide-setup >> build.log 2>&1
if errorlevel 1 goto failed
if not exist dist mkdir dist
copy /y "target\release\OxideBrowserSetup.exe" "dist\OxideBrowserSetup.exe" >> build.log
echo BUILD OK >> build.log
start "" "target\release\oxide-browser.exe"
exit /b 0
:failed
echo BUILD FAILED >> build.log
echo Build failed - see build.log
timeout /t 5 >nul
exit /b 1
