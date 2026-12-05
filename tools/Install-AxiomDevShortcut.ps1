param([switch]$Desktop)
$ErrorActionPreference = 'Stop'
$repo = (Resolve-Path (Join-Path $PSScriptRoot '..')).Path
$folder = if ($Desktop) { [Environment]::GetFolderPath('Desktop') } else { $repo }
$shell = New-Object -ComObject WScript.Shell
$shortcut = $shell.CreateShortcut((Join-Path $folder 'Axiom Dev Panel.lnk'))
$shortcut.TargetPath = Join-Path $env:WINDIR 'System32\wscript.exe'
$shortcut.Arguments = '"' + (Join-Path $repo 'AxiomDev.vbs') + '"'
$shortcut.WorkingDirectory = $repo
$shortcut.Description = 'Open AXIOM Dev. Reuses one app window and one worker; updates automatically.'
$shortcut.WindowStyle = 7
$shortcut.Hotkey = 'CTRL+ALT+A'
$shortcut.IconLocation = (Join-Path $env:WINDIR 'System32\shell32.dll') + ',21'
$shortcut.Save()
Write-Output (Join-Path $folder 'Axiom Dev Panel.lnk')
