@echo off
setlocal
rem Inicia PLOMO Launcher v2 en modo desarrollo (ventana nativa Tauri + recarga en caliente Vite).
rem Vite corre en la ruta real (evita bucle de watcher en unidades subst) y Cargo usa P:\ para OUT_DIR sin espacios.
subst P: "%~dp0." >nul 2>&1
set "CARGO_TARGET_DIR=P:\src-tauri\target"
if exist "%USERPROFILE%\.cargo\winlibs-fix.specs" (
  for %%I in ("%USERPROFILE%\.cargo\winlibs-fix.specs") do set "RUSTFLAGS=-C link-arg=-specs=%%~sI"
)
cd /d "%~dp0."
call npm.cmd run tauri dev
endlocal
