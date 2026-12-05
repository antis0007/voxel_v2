@echo off
rem OpenCode for this repository with every provider the owner has. See tools\axiom-dev\opencode-cli.mjs.
rem   AxiomCode.cmd            the terminal UI          AxiomCode.cmd setup     connect, hand over keys, report
rem   AxiomCode.cmd run ...    one headless prompt      AxiomCode.cmd limits    every limit in one table
cd /d "%~dp0"
if /i "%~1"=="limits" (node tools\axiom-dev\limits-cli.mjs %2 %3) else (node tools\axiom-dev\opencode-cli.mjs %*)
