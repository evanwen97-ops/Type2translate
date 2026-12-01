@echo off
chcp 65001 >nul
setlocal

cd /d "%~dp0"

echo [1/2] Building Type2translate.exe (Rust Release, LTO + strip)...
cargo build --release
if errorlevel 1 (
    echo.
    echo [ERROR] Cargo build failed!
    exit /b 1
)

echo [2/2] Copying executable to dist\Type2translate.exe...
if not exist "dist" mkdir "dist"
copy /Y "target\release\Type2translate.exe" "dist\Type2translate.exe" >nul
if errorlevel 1 (
    echo [ERROR] Failed to copy executable - make sure Type2translate.exe is not running.
    exit /b 1
)

echo.
echo [SUCCESS] Build complete: "%~dp0dist\Type2translate.exe"
echo Note: config.json will be saved next to Type2translate.exe automatically.
endlocal
