@echo off
chcp 65001 >nul
setlocal
cd /d "%~dp0"
echo [DB Studio] 正在构建 Windows Server 2012 R2 兼容部署包 [package:legacy]...
call pnpm run package:legacy
if errorlevel 1 (
  echo [失败] Server 2012 R2 兼容包构建失败，错误码：%errorlevel%
  pause
  exit /b %errorlevel%
)
echo [完成] Server 2012 R2 兼容包已输出至 release-tauri\legacy\
pause
endlocal
