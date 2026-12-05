param(
    [string]$BuildProfile = 'release-fast',
    [string]$Package = 'minecraft_style_voxel_prototype'
)
# Builds the review executable even while another session is running it.
# Windows refuses to overwrite a running exe ("failed to remove file ... Access is
# denied") but allows renaming it, so a locked exe is moved aside first; the
# running process keeps its image. Old renamed copies are deleted once unlocked.
# Review-VisualDirection.ps1 runs a snapshot copy, so captures never cause the lock.
$ErrorActionPreference = 'Stop'
$repo = Split-Path $PSScriptRoot -Parent
Set-Location -LiteralPath $repo
$dir = Join-Path $repo "target/$BuildProfile"
$exe = Join-Path $dir "$Package.exe"

function Test-Locked([string]$path) {
    try { $s = [IO.File]::Open($path, 'Open', 'ReadWrite', 'None'); $s.Close(); return $false }
    catch { return $true }
}

Get-ChildItem -LiteralPath $dir -Filter "$Package.locked-*.exe" -ErrorAction SilentlyContinue |
    Where-Object { -not (Test-Locked $_.FullName) } | Remove-Item -Force -ErrorAction SilentlyContinue
if ((Test-Path -LiteralPath $exe) -and (Test-Locked $exe)) {
    $aside = "$Package.locked-$(Get-Date -Format yyyyMMdd-HHmmss).exe"
    Rename-Item -LiteralPath $exe -NewName $aside
    Write-Output "Moved running exe aside: $aside"
}
$ErrorActionPreference = 'Continue'
cargo build --profile $BuildProfile -p $Package
$code = $LASTEXITCODE
$ErrorActionPreference = 'Stop'
if ($code -ne 0) {
    throw "cargo build failed ($code). If the error is in files you did not edit, a peer session is mid-change; retry later rather than repairing it."
}
Write-Output "Built $exe"
