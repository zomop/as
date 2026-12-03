@echo off
rem One-time setup for puh-username-finder on Windows.
rem Installs what is missing (Rust, Node.js, Playwright's Chromium) and builds
rem the release executable. Run it from anywhere; it works in the repository.
setlocal EnableExtensions EnableDelayedExpansion
cd /d "%~dp0"
title puh-username-finder setup

echo ============================================================
echo  puh-username-finder setup
echo ============================================================
echo.

if not exist "Cargo.toml" (
    echo [error] Cargo.toml was not found. Run setup.bat from the repository folder.
    exit /b 1
)

echo [1/4] Rust toolchain
call :ensure_cargo
if errorlevel 1 goto :fail
echo.

echo [2/4] Node.js
call :ensure_node
if errorlevel 1 goto :fail
echo.

echo [3/4] Playwright and its Chromium browser
call :ensure_playwright
if errorlevel 1 goto :fail
echo.

echo [4/4] Release build
call :build
if errorlevel 1 goto :fail

echo.
echo ============================================================
echo  Setup finished.
echo  Start the program with:  run.bat
echo ============================================================
exit /b 0

:fail
echo.
echo Setup did not finish. Fix the problem shown above and run setup.bat again.
exit /b 1

rem ------------------------------------------------------------------
rem Makes programs installed by this script visible in this session.
rem ------------------------------------------------------------------
:refresh_path
for /f "delims=" %%P in ('powershell -NoProfile -Command "[Environment]::GetEnvironmentVariable('Path','Machine') + ';' + [Environment]::GetEnvironmentVariable('Path','User')"') do set "PATH=%%P;!PATH!"
set "PATH=%USERPROFILE%\.cargo\bin;C:\Program Files\nodejs;!PATH!"
exit /b 0

rem ------------------------------------------------------------------
:ensure_cargo
where cargo >nul 2>nul
if not errorlevel 1 (
    for /f "delims=" %%V in ('cargo --version') do echo [ok] %%V
    exit /b 0
)
echo [..] Rust was not found. Installing it with rustup...
set "RUSTUP_EXE=%TEMP%\rustup-init.exe"
powershell -NoProfile -ExecutionPolicy Bypass -Command "$ProgressPreference='SilentlyContinue'; Invoke-WebRequest -Uri 'https://win.rustup.rs/x86_64' -OutFile '%RUSTUP_EXE%'"
if errorlevel 1 (
    echo [error] Could not download rustup. Install Rust from https://rustup.rs and run setup.bat again.
    exit /b 1
)
"%RUSTUP_EXE%" -y --default-toolchain stable --profile minimal --no-modify-path
if errorlevel 1 (
    echo [error] The Rust installation failed.
    exit /b 1
)
call :refresh_path
where cargo >nul 2>nul
if errorlevel 1 (
    echo [error] cargo is still not on the PATH. Open a new terminal and run setup.bat again.
    exit /b 1
)
for /f "delims=" %%V in ('cargo --version') do echo [ok] %%V
exit /b 0

rem ------------------------------------------------------------------
:ensure_node
where node >nul 2>nul
if errorlevel 1 (
    echo [..] Node.js was not found. Installing the LTS release with winget...
    where winget >nul 2>nul
    if errorlevel 1 (
        echo [error] winget is not available. Install Node.js 20 or newer from https://nodejs.org and run setup.bat again.
        exit /b 1
    )
    winget install --id OpenJS.NodeJS.LTS -e --source winget --accept-package-agreements --accept-source-agreements --silent
    call :refresh_path
)
where node >nul 2>nul
if errorlevel 1 (
    echo [error] Node.js is still not on the PATH. Open a new terminal and run setup.bat again.
    exit /b 1
)
set "NODE_MAJOR="
for /f "delims=" %%V in ('node -p "parseInt(process.versions.node)"') do set "NODE_MAJOR=%%V"
if not defined NODE_MAJOR (
    echo [error] Could not read the Node.js version.
    exit /b 1
)
if !NODE_MAJOR! LSS 20 (
    echo [error] Node.js !NODE_MAJOR! is too old. Playwright needs Node.js 20 or newer.
    exit /b 1
)
for /f "delims=" %%V in ('node --version') do echo [ok] Node.js %%V
exit /b 0

rem ------------------------------------------------------------------
:ensure_playwright
if not exist "package.json" (
    echo [error] package.json was not found. Run setup.bat from the repository folder.
    exit /b 1
)
echo [..] Installing the Playwright package (npm install)...
call npm install --no-audit --no-fund
if errorlevel 1 (
    echo [error] npm install failed.
    exit /b 1
)
echo [..] Downloading the Chromium browser for Playwright, about 150 MB...
call npx --yes playwright install chromium
if errorlevel 1 (
    echo [error] Could not download Chromium. Check the network, or use an installed
    echo      Chrome or Edge instead:  puh-username-finder check --channel chrome
    exit /b 1
)
echo [ok] Playwright is ready.
exit /b 0

rem ------------------------------------------------------------------
:build
echo [..] Building the release executable (cargo build --release)...
call cargo build --release
if errorlevel 1 (
    echo [error] The build failed.
    exit /b 1
)
if not exist "target\release\puh-username-finder.exe" (
    echo [error] The executable was not produced.
    exit /b 1
)
echo [ok] Built target\release\puh-username-finder.exe
exit /b 0
