@echo off
rem Lets phones on your home network reach GTA6Lens (Private networks only).
rem Asks for administrator rights once. Safe to run again.
net session >nul 2>&1
if %errorlevel% neq 0 (
    powershell -NoProfile -Command "Start-Process -FilePath '%~f0' -Verb RunAs"
    exit /b
)
set "APP=%~dp0GTA6Lens.exe"
set "MTX=%~dp0_internal\vendor\mediamtx\mediamtx.exe"
netsh advfirewall firewall delete rule name="GTA6Lens" >nul 2>&1
netsh advfirewall firewall delete rule name="GTA6Lens media" >nul 2>&1
netsh advfirewall firewall add rule name="GTA6Lens" dir=in action=allow program="%APP%" profile=private enable=yes >nul
netsh advfirewall firewall add rule name="GTA6Lens media" dir=in action=allow program="%MTX%" profile=private enable=yes >nul
echo.
echo GTA6Lens is allowed on Private networks.
echo If your phone still can't connect, set your Wi-Fi to Private in
echo Windows Settings ^> Network ^& internet ^> Wi-Fi ^> your network.
echo.
pause
