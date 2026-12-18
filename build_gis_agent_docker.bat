@echo off
chcp 65001 >nul
setlocal
cd /d "%~dp0"
echo [GIS AI 助手] 正在构建 Docker 镜像 [db-studio/gis-agent-standalone:latest]...
call pnpm run package:gis-agent:docker
if errorlevel 1 (
  echo [失败] Docker 镜像构建失败，请确认本机已安装并启动 Docker Desktop。
  pause
  exit /b %errorlevel%
)
echo [完成] Docker 镜像构建成功：db-studio/gis-agent-standalone:latest
echo 可运行：docker compose -f apps/gis-agent-standalone/docker-compose.yml up -d
pause
endlocal
