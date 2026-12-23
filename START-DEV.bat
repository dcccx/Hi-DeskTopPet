@echo off
chcp 65001 >nul
cd /d "%~dp0"
echo.
echo  ============================================
echo   Hi-DesktopPet - Dev Launch (pre-release validation)
echo  ============================================
echo.
echo  [1/2] Cleaning stale dev processes...
powershell -NoProfile -ExecutionPolicy Bypass -File "%~dp0scripts\dev-launch.ps1"
echo.
echo  [2/2] Starting Tauri dev...
echo  (first Rust build may take a while; window appears when ready)
echo.
call npm run tauri:dev
echo.
echo  Dev session ended. Press any key to close.
pause >nul
