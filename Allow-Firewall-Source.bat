@echo off
rem Lets phones reach GTA6Lens when it runs from this source folder
rem (Start-GTA6Lens.bat): Python 3.12 serves the phone page, MediaMTX the
rem live view. Private networks only. Asks for administrator rights once.
net session >nul 2>&1
if %errorlevel% neq 0 (
    powershell -NoProfile -Command "Start-Process -FilePath '%~f0' -Verb RunAs"
    exit /b
)
for /f "delims=" %%P in ('py -3.12 -c "import sys,os; print(os.path.join(os.path.dirname(sys.executable), 'pythonw.exe'))"') do set "PYW=%%P"
for /f "delims=" %%P in ('py -3.12 -c "import sys; print(sys.executable)"') do set "PY=%%P"
set "MTX=%~dp0vendor\mediamtx\mediamtx.exe"
netsh advfirewall firewall delete rule name="GTA6Lens (source) python" >nul 2>&1
netsh advfirewall firewall delete rule name="GTA6Lens (source) pythonw" >nul 2>&1
netsh advfirewall firewall delete rule name="GTA6Lens (source) media" >nul 2>&1
netsh advfirewall firewall add rule name="GTA6Lens (source) python" dir=in action=allow program="%PY%" profile=private enable=yes >nul
netsh advfirewall firewall add rule name="GTA6Lens (source) pythonw" dir=in action=allow program="%PYW%" profile=private enable=yes >nul
netsh advfirewall firewall add rule name="GTA6Lens (source) media" dir=in action=allow program="%MTX%" profile=private enable=yes >nul
echo.
echo GTA6Lens (source folder) is allowed on Private networks.
echo.
pause
