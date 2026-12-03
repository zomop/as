@echo off
rem Starts puh-username-finder. Any arguments are passed on, for example:
rem     run.bat check --limit 50
rem     run.bat generate --limit 500
rem With no arguments the interactive menu opens.
setlocal EnableExtensions
cd /d "%~dp0"
set "EXE=target\release\puh-username-finder.exe"

if not exist "%EXE%" (
    echo The program has not been built yet. Running setup.bat first...
    call setup.bat
    if errorlevel 1 exit /b 1
    if not exist "%EXE%" (
        echo [!!] setup.bat did not produce the executable.
        exit /b 1
    )
)

"%EXE%" %*
exit /b %ERRORLEVEL%
