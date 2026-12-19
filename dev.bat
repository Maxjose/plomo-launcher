@echo off
setlocal
rem Inicia PLOMO Launcher v2 en modo desarrollo (ventana nativa Tauri + recarga en caliente Vite).
subst P: "%~dp0." >nul 2>&1
if exist "%USERPROFILE%\.cargo\winlibs-fix.specs" (
  for %%I in ("%USERPROFILE%\.cargo\winlibs-fix.specs") do set "RUSTFLAGS=-C link-arg=-specs=%%~sI"
)
cd /d P:\
call npm.cmd run tauri dev
endlocal
