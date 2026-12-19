@echo off
rem Engineered by uncoalesced
rem Windows CMD & Win+R launcher for Peridot CLI (zero telemetry).
rem Primary gateway: https://uncoalesced.com/install.ps1
rem Fallback raw URL: https://raw.githubusercontent.com/uncoalesced/PeridotCLI/main/scripts/install.ps1

setlocal
echo [peridot] Launching PowerShell installer...
curl.exe -fsSL https://uncoalesced.com/install.ps1 -o "%TEMP%\peridot-install.ps1" 2>nul
if errorlevel 1 (
  echo [peridot] Primary gateway unavailable; falling back to GitHub raw...
  curl.exe -fsSL https://raw.githubusercontent.com/uncoalesced/PeridotCLI/main/scripts/install.ps1 -o "%TEMP%\peridot-install.ps1"
)
if errorlevel 1 (
  echo [peridot] Download failed. Check your connection and retry.
  pause
  exit /b 1
)
powershell -NoProfile -ExecutionPolicy Bypass -File "%TEMP%\peridot-install.ps1"
set "RC=%ERRORLEVEL%"
del /q "%TEMP%\peridot-install.ps1" >nul 2>&1
if not "%RC%"=="0" (
  echo [peridot] Installer exited with code %RC%.
  pause
  exit /b %RC%
)
echo [peridot] Done. Open a new terminal and run: peridot onboarding
endlocal
