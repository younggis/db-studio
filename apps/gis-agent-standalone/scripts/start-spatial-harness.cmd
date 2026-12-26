@echo off
setlocal
cd /d "%~dp0"
"server\node.exe" "server\launch.mjs"
if errorlevel 1 pause
