@echo off
cd /d "%~dp0"
powershell -NoProfile -ExecutionPolicy Bypass -Command "& './tools/Review-TorchFlames.ps1' -Label ('torch-tiers-live-' + (Get-Date -Format yyyyMMdd-HHmmss)) -Executable 'target/tunable-fire/torch-tech-tiers.exe' -StyleFile 'target/tunable-fire/review-style.ron' -Technology iron -TorchDetail world -TemperatureC 900 -Seconds 3600 -CaptureInterval 60 -Show"
if errorlevel 1 pause
