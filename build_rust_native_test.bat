@echo off
chcp 65001 >nul
setlocal
cd /d "%~dp0"
if exist "%USERPROFILE%\.cargo\bin" set "PATH=%USERPROFILE%\.cargo\bin;%PATH%"
echo [Rust 原生版] 正在快速编译测试版 [cargo build -p app-native]...
rem
cargo build --manifest-path "%~dp0crates\Cargo.toml" -p app-native
if errorlevel 1 (
  echo [失败] Rust 原生版快速编译失败，错误码：%errorlevel%
  rem
  pause
  exit /b %errorlevel%
)
echo [完成] 测试版程序已输出至 crates\target\debug\db-studio-next.exe
rem
pause
endlocal
