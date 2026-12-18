@echo off
chcp 65001 >nul
setlocal
cd /d "%~dp0"
echo [GIS AI 助手] 正在构建独立运行部署包 [package:gis-agent]...
call pnpm run package:gis-agent
if errorlevel 1 (
  echo [失败] 独立 GIS AI 助手部署包构建失败，错误码：%errorlevel%
  pause
  exit /b %errorlevel%
)
echo [完成] 独立 GIS AI 助手部署包已输出至 release-gis-agent\
pause
endlocal
