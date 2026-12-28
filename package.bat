@echo off
chcp 65001 >nul
setlocal
cd /d "%~dp0"

if not "%~1"=="" (
  node "%~dp0scripts\release.mjs" %*
  exit /b %errorlevel%
)

:menu
echo ============================================================
echo   DB Studio ^& Spatial Harness - 统一打包中心
echo   所有打包产物统一输出至：release\
echo ============================================================
echo.
echo   --- Web / Tauri 版 ---
echo   [1] Web 本地测试版        -^> release\web-test\
echo   [2] Web 现代版正式包      -^> release\web-modern\   (Win10/11 / Server 2016+)
echo   [3] Web 2012 R2 兼容正式包 -^> release\web-legacy\   (含 WebView2 109 + Node 18)
echo.
echo   --- Rust 原生 GPU 版 ---
echo   [4] Rust 快速测试版       -^> release\rust-native-test\
echo   [5] Rust 正式免安装包+ZIP -^> release\rust-native\
echo.
echo   --- Spatial Harness 独立版 ---
echo   [6] Spatial Harness 便携包 -^> release\spatial-harness\
echo   [7] Spatial Harness Docker 镜像
echo   [8] 启动 Spatial Harness 本地开发模式
echo.
echo   --- 批量 ---
echo   [9] 一键打包全部正式版 (Web 现代 + Web 2012 + Rust + 独立版)
echo   [0] 退出
echo.
set "choice="
set /p "choice=请输入序号并回车 [0-9]: "

if "%choice%"=="1" call :run_release web-test & goto done
if "%choice%"=="2" call :run_release web-modern & goto done
if "%choice%"=="3" call :run_release web-legacy & goto done
if "%choice%"=="4" call :run_release rust-test & goto done
if "%choice%"=="5" call :run_release rust-release & goto done
if "%choice%"=="6" call :run_release harness-standalone & goto done
if "%choice%"=="7" call :run_release harness-docker & goto done
if "%choice%"=="8" (
  call pnpm run gis-agent:dev
  goto done
)
if "%choice%"=="9" call :run_release all & goto done
if "%choice%"=="0" exit /b 0

echo 无效输入，请重新选择。
echo.
goto menu

:run_release
node "%~dp0scripts\release.mjs" %1
if errorlevel 1 (
  echo.
  echo [失败] 打包目标 [%1] 执行失败，错误码：%errorlevel%
)
exit /b %errorlevel%

:done
echo.
pause
endlocal
