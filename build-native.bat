@echo off
rem Builds GTA6Lens's camera mod and its loader, then copies them into vendor\companion.
rem Needs Rust (x86_64-pc-windows-msvc) and the Visual Studio Build Tools.
setlocal
cd /d "%~dp0"
pushd mod || exit /b 1
cargo build --release || (popd & exit /b 1)
popd
pushd injector || exit /b 1
cargo build --release || (popd & exit /b 1)
popd
if not exist vendor\companion mkdir vendor\companion
copy /y mod\target\x86_64-pc-windows-msvc\release\gta6lens_cam.dll vendor\companion\ >nul || exit /b 1
copy /y injector\target\release\gta6lens-inject.exe vendor\companion\ >nul || exit /b 1
echo Built: vendor\companion\gta6lens_cam.dll and gta6lens-inject.exe
