@echo off
rem Axiom Dev Panel: starts the local dev-tools server and opens it in the browser.
rem Pass -NoBrowser to start the background worker and print the URL.
title Axiom Dev Panel
cd /d "%~dp0"
powershell -NoProfile -ExecutionPolicy Bypass -File "%~dp0tools\Open-AxiomDev.ps1" %*
if errorlevel 1 pause
