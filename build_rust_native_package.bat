@echo off
chcp 65001 >nul
setlocal
cd /d "%~dp0"
if exist "%USERPROFILE%\.cargo\bin" set "PATH=%USERPROFILE%\.cargo\bin;%PATH%"
echo [Rust 原生版] 正在编译 release 并生成免安装交付包...
rem
cargo build --manifest-path "%~dp0crates\Cargo.toml" --release -p app-native
if errorlevel 1 (
  echo [失败] Rust 原生版 release 编译失败，错误码：%errorlevel%
  rem
  pause
  exit /b %errorlevel%
)
set "SRC=%~dp0crates\target\release\db-studio-next.exe"
set "DIST=%~dp0release-native\db-studio-next-0.1.0-win64"
set "ZIP=%~dp0release-native\db-studio-next-0.1.0-win64.zip"
if not exist "%SRC%" (
  echo [失败] 未找到编译产物：%SRC%
  rem
  pause
  exit /b 1
)
if not exist "%DIST%" mkdir "%DIST%"
copy /Y "%SRC%" "%DIST%\db-studio-next.exe" >nul
if errorlevel 1 (
  echo [失败] 复制可执行文件失败。
  rem
  pause
  exit /b 1
)
if exist "%ZIP%" del /F /Q "%ZIP%"
where tar.exe >nul 2>nul
if errorlevel 1 (
  powershell -NoProfile -ExecutionPolicy Bypass -Command "Compress-Archive -Path '%DIST%' -DestinationPath '%ZIP%' -Force"
) else (
  tar.exe -a -cf "%ZIP%" -C "%~dp0release-native" "db-studio-next-0.1.0-win64"
)
if errorlevel 1 (
  echo [失败] 生成 ZIP 交付包失败。
  rem
  pause
  exit /b 1
)
echo [完成] 交付包已输出至 release-native\db-studio-next-0.1.0-win64\
rem
echo [完成] 压缩包已输出至 release-native\db-studio-next-0.1.0-win64.zip
rem
pause
endlocal
