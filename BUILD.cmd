@echo off
setlocal
cd /d "%~dp0"
powershell.exe -NoProfile -ExecutionPolicy Bypass -File "%~dp0build-v110.ps1" -Profile dist
set "BUILD_EXIT=%ERRORLEVEL%"
echo.
if not "%BUILD_EXIT%"=="0" echo Build failed. Exit code: %BUILD_EXIT%
if "%BUILD_EXIT%"=="0" echo Build completed. See target\dist.
pause
exit /b %BUILD_EXIT%
