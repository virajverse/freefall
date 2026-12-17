@echo off
setlocal
rem Freefall Windows Native UI launcher (no console popup once freefall-ui.exe runs)
set "HERE=%~dp0"
if exist "%HERE%..\..\target\release\freefall-ui.exe" (
    start "" "%HERE%..\..\target\release\freefall-ui.exe" %*
    exit /b 0
)
if exist "%HERE%..\..\..\..\ft\release\freefall-ui.exe" (
    start "" "%HERE%..\..\..\..\ft\release\freefall-ui.exe" %*
    exit /b 0
)
if exist "%HERE%..\bin\freefall-ui.exe" (
    start "" "%HERE%..\bin\freefall-ui.exe" %*
    exit /b 0
)
echo Could not find freefall-ui.exe. Build it with:
echo   cd clients ^&^& cargo build --release -p freefall-windows --bin freefall-ui
pause
exit /b 1
