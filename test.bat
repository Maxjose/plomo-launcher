@echo off
setlocal
rem Verifica TypeScript/Vite y ejecuta los tests unitarios de Rust.
subst P: "%~dp0." >nul 2>&1
set "CARGO_TARGET_DIR=P:\src-tauri\target"
if exist "%USERPROFILE%\.cargo\winlibs-fix.specs" (
  for %%I in ("%USERPROFILE%\.cargo\winlibs-fix.specs") do set "RUSTFLAGS=-C link-arg=-specs=%%~sI"
)
cd /d "%~dp0."
call npm.cmd run build || exit /b 1
cd /d "%~dp0src-tauri"
cargo test --lib --bins || exit /b 1
endlocal
