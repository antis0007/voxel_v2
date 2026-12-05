' Silent app entry point. The PowerShell launcher reports startup errors in a dialog.
Option Explicit
Dim shell, fso, root, command
Set shell = CreateObject("WScript.Shell")
Set fso = CreateObject("Scripting.FileSystemObject")
root = fso.GetParentFolderName(WScript.ScriptFullName)
command = "powershell.exe -NoProfile -ExecutionPolicy Bypass -File """ & root & "\tools\Open-AxiomDev.ps1"" -AppWindow"
shell.Run command, 0, False
