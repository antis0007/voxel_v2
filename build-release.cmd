@echo off
rem Ship build for other people's machines.
rem
rem A build made with -C target-cpu=native (handy for a local test) contains instructions only this CPU has and
rem dies with an illegal instruction on any other machine. A build for a friend therefore uses the x86-64-v2
rem baseline (SSE4.2 and POPCNT: every 64-bit CPU from 2009 on), the same decision docs/specs/ADDENDUM_B_HARDWARE.md
rem records. The GPU is not a build-time choice: wgpu selects DX12 or Vulkan at runtime, and the app picks its
rem quality profile from the detected CPU, memory and adapter (low_spec::report_hardware prints that line).
rem
rem Usage: build-release.cmd          portable exe  -> target\release\minecraft_style_voxel_prototype.exe
rem        build-release.cmd native   this CPU only -> fastest, not shareable
setlocal
cd /d "%~dp0"
if /i "%~1"=="native" (
  set "RUSTFLAGS=-C target-cpu=native"
  echo [build] native: this exe runs on this CPU only, do not send it to anyone
) else (
  set "RUSTFLAGS=-C target-cpu=x86-64-v2"
  echo [build] portable: x86-64-v2 baseline, runs on any 64-bit CPU from 2009 on
)
echo [build] RUSTFLAGS=%RUSTFLAGS%
cargo build --release -p minecraft_style_voxel_prototype --bin minecraft_style_voxel_prototype
if errorlevel 1 (
  echo [build] FAILED
  exit /b 1
)
for %%F in (target\release\minecraft_style_voxel_prototype.exe) do echo [build] exe=%%~fF bytes=%%~zF built=%%~tF
certutil -hashfile target\release\minecraft_style_voxel_prototype.exe SHA256 | findstr /v ":"
