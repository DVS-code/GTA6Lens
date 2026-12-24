@echo off
rem Builds GTA6Lens's camera mod and its loader, then copies them into vendor\companion.
rem With the trainer\ folder there (VITrainer's source, not in the public repository) it builds the trainer too.
rem Needs Rust (x86_64-pc-windows-msvc) and the Visual Studio Build Tools.
setlocal
cd /d "%~dp0"
rem No Windows user name in what gets released: folder names inside the files start at "~".
set "FLAGS=target.x86_64-pc-windows-msvc.rustflags=['--remap-path-prefix=%USERPROFILE%=~']"
set "OUT=%~dp0vendor\companion"
if not exist "%OUT%" mkdir "%OUT%"

pushd mod || exit /b 1
cargo build --release --config "%FLAGS%" || (popd & exit /b 1)
popd
pushd injector || exit /b 1
cargo build --release --config "%FLAGS%" || (popd & exit /b 1)
popd
copy /y mod\target\x86_64-pc-windows-msvc\release\gta6lens_cam.dll "%OUT%\" >nul || exit /b 1
copy /y injector\target\release\gta6lens-inject.exe "%OUT%\" >nul || exit /b 1
echo Built: vendor\companion\gta6lens_cam.dll and gta6lens-inject.exe

if not exist trainer\mods\examples\trainer\Cargo.toml (
    echo No trainer\ folder: GTA6Lens is built without the trainer.
    exit /b 0
)
pushd trainer\mods\examples\trainer || exit /b 1
cargo build --release --locked --config "%FLAGS%" || (popd & exit /b 1)
popd
pushd trainer || exit /b 1
cargo build --release -p vitrainer-pictures --config "%FLAGS%" || (popd & exit /b 1)
popd
copy /y trainer\mods\examples\trainer\target\x86_64-pc-windows-msvc\release\vitrainer.dll "%OUT%\" >nul || exit /b 1
copy /y trainer\target\release\vitrainer-pictures.exe "%OUT%\" >nul || exit /b 1
copy /y trainer\mods\examples\trainer\VITrainer.toml "%OUT%\" >nul || exit /b 1
copy /y trainer\LICENSE "%OUT%\VITRAINER-LICENSE.txt" >nul || exit /b 1
copy /y trainer\LICENSE-catalog-and-themes.txt "%OUT%\VITRAINER-LICENSE-catalog-and-themes.txt" >nul || exit /b 1
echo Built: vendor\companion\vitrainer.dll and vitrainer-pictures.exe
