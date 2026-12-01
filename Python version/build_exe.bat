@echo off
chcp 65001 >nul
setlocal

cd /d "%~dp0"

echo [1/3] Checking PyInstaller...
python -m PyInstaller --version >nul 2>&1
if errorlevel 1 (
    echo PyInstaller not found. Installing...
    pip install pyinstaller
    if errorlevel 1 (
        echo Failed to install PyInstaller.
        exit /b 1
    )
)

echo [2/3] Generating application icon...
if not exist "assets\app.ico" (
    python scripts\gen_icon.py
)

echo [3/3] Building Type2translate.exe (one-file, no console)...
python -m PyInstaller ^
    --noconfirm ^
    --clean ^
    --onefile ^
    --noconsole ^
    --name "Type2translate" ^
    --icon "assets\app.ico" ^
    --hidden-import "pynput.keyboard._win32" ^
    --hidden-import "pynput.mouse._win32" ^
    --hidden-import "comtypes.stream" ^
    --exclude-module "PyQt5" ^
    --exclude-module "PySide6" ^
    --exclude-module "PyQt6.QtWebEngine" ^
    --exclude-module "PyQt6.QtWebEngineCore" ^
    --exclude-module "PyQt6.QtWebEngineWidgets" ^
    --exclude-module "PyQt6.QtQml" ^
    --exclude-module "PyQt6.QtQuick" ^
    --exclude-module "PyQt6.QtMultimedia" ^
    --exclude-module "PyQt6.QtSql" ^
    --exclude-module "PyQt6.QtNetwork" ^
    --exclude-module "tkinter" ^
    --exclude-module "matplotlib" ^
    --exclude-module "numpy" ^
    --exclude-module "scipy" ^
    --exclude-module "pandas" ^
    --exclude-module "numba" ^
    --exclude-module "llvmlite" ^
    --exclude-module "PIL" ^
    --exclude-module "lxml" ^
    --exclude-module "pygame" ^
    --exclude-module "cv2" ^
    --exclude-module "sklearn" ^
    --exclude-module "torch" ^
    --exclude-module "whisper" ^
    --exclude-module "sympy" ^
    --exclude-module "IPython" ^
    --exclude-module "jupyter" ^
    --exclude-module "notebook" ^
    --exclude-module "pytest" ^
    --exclude-module "sqlalchemy" ^
    --exclude-module "pyarrow" ^
    --exclude-module "openpyxl" ^
    --exclude-module "docx" ^
    --exclude-module "fitz" ^
    main.py

if errorlevel 1 (
    echo.
    echo [ERROR] Build failed!
    exit /b 1
)

echo.
echo [SUCCESS] Build complete: "%~dp0dist\Type2translate.exe"
echo Note: config.json will be saved next to Type2translate.exe automatically.
endlocal
