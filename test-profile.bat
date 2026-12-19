@echo off
rem Runs the freshly built Oxide (from make-installer.bat) in a separate "Test" profile,
rem so testing never touches your real tabs, passwords or settings.
cd /d "%~dp0"
start "" "target\package\release\oxide-browser.exe" --profile=Test
