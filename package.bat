@echo off
chcp 65001 >nul
setlocal
cd /d "%~dp0"

:menu
echo ============================================================
echo   DB Studio ^& GIS AI 助手 - 统一打包快捷菜单
rem
echo ============================================================
echo.
echo   [1] 本地测试包 - 快速构建桌面 exe，不打安装包
rem
echo   [2] 现代版正式部署包 - Win10/11 / Server 2016+
rem
echo   [3] Windows Server 2012 R2 兼容部署包 - 随包 WebView2 109 + Node 18
rem
echo   [4] 独立 GIS AI 助手部署包 - 免安装目录 + ZIP + 一键启动脚本
rem
echo   [5] 独立 GIS AI 助手 Docker 镜像 - 含 GDAL + SpatiaLite
rem
echo   [6] 启动独立 GIS AI 助手开发模式 - 本地热重载调试
rem
echo   [7] Rust 原生版快速测试编译 - cargo build debug exe，不打安装包
rem
echo   [8] Rust 原生版正式交付包 - cargo release + 免安装目录 + ZIP
rem
echo   [0] 退出
rem
echo.
set "choice="
set /p "choice=请输入序号并回车 [0-8]: "

if "%choice%"=="1" (
  call "%~dp0build_test_package.bat"
  goto end
)
if "%choice%"=="2" (
  call "%~dp0build_modern_package.bat"
  goto end
)
if "%choice%"=="3" (
  call "%~dp0build_legacy_package.bat"
  goto end
)
if "%choice%"=="4" (
  call "%~dp0build_gis_agent_standalone.bat"
  goto end
)
if "%choice%"=="5" (
  call "%~dp0build_gis_agent_docker.bat"
  goto end
)
if "%choice%"=="6" (
  call pnpm run gis-agent:dev
  goto end
)
if "%choice%"=="7" (
  call "%~dp0build_rust_native_test.bat"
  goto end
)
if "%choice%"=="8" (
  call "%~dp0build_rust_native_package.bat"
  goto end
)
if "%choice%"=="0" exit /b 0

echo 无效输入，请重新选择。
rem
goto menu

:end
endlocal
