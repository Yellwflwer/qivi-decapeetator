@echo off
setlocal enabledelayedexpansion
title QIVI DecaPEEtator - Windows Installer

:: Tu dong xin quyen Administrator
net session >nul 2>&1
if %errorlevel% neq 0 (
    echo Requesting Administrator privileges...
    powershell -Command "Start-Process '%~f0' -Verb RunAs"
    exit /b
)

set "BASE_DIR=%~dp0"
set "SRC_DIR=%BASE_DIR%"
if not exist "%SRC_DIR%qivi_decapeetator.vst3" (
    if exist "%BASE_DIR%target\bundled\qivi_decapeetator.vst3" (
        set "SRC_DIR=%BASE_DIR%target\bundled\"
    )
)

set "VST3_DEST=C:\Program Files\Common Files\VST3"
set "CLAP_DEST=C:\Program Files\Common Files\CLAP"
set "INSTALLED=0"

echo ============================================
echo   Installing QIVI DecaPEEtator (Windows)
echo ============================================
echo.

if exist "%SRC_DIR%qivi_decapeetator.vst3" (
    if not exist "%VST3_DEST%" mkdir "%VST3_DEST%"
    echo [1/2] Installing VST3 to "%VST3_DEST%"...
    if exist "%VST3_DEST%\qivi_decapeetator.vst3" rmdir /S /Q "%VST3_DEST%\qivi_decapeetator.vst3"
    xcopy /E /I /Y "%SRC_DIR%qivi_decapeetator.vst3" "%VST3_DEST%\qivi_decapeetator.vst3" >nul
    echo       VST3 installed successfully.
    set "INSTALLED=1"
) else (
    echo [!] qivi_decapeetator.vst3 not found.
)

if exist "%SRC_DIR%qivi_decapeetator.clap" (
    if not exist "%CLAP_DEST%" mkdir "%CLAP_DEST%"
    echo [2/2] Installing CLAP to "%CLAP_DEST%"...
    copy /Y "%SRC_DIR%qivi_decapeetator.clap" "%CLAP_DEST%\qivi_decapeetator.clap" >nul
    echo       CLAP installed successfully.
    set "INSTALLED=1"
) else (
    echo [!] qivi_decapeetator.clap not found.
)

echo.
if "%INSTALLED%"=="1" (
    echo Done! Restart or rescan plugins in your DAW.
) else (
    echo ERROR: No plugin bundles found in script folder or target\bundled\.
    echo Run: cargo xtask bundle qivi_decapeetator --release
)
echo.
pause
