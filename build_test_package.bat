@echo off
chcp 65001 >nul
setlocal
cd /d "%~dp0"
echo [DB Studio] 正在构建本地测试包 [package:test]...
call pnpm run package:test
if errorlevel 1 (
  echo [失败] 本地测试包构建失败，错误码：%errorlevel%
  pause
  exit /b %errorlevel%
)
echo [完成] 本地测试包构建成功！
pause
endlocal
