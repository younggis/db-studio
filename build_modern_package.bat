@echo off
chcp 65001 >nul
setlocal
cd /d "%~dp0"
echo [DB Studio] 正在构建现代版正式部署包 [Win10/11 / Server 2016+]...
call pnpm run package:modern
if errorlevel 1 (
  echo [失败] 现代版部署包构建失败，错误码：%errorlevel%
  pause
  exit /b %errorlevel%
)
echo [完成] 现代版部署包已输出至 release-tauri\modern\
pause
endlocal
