param(
    [string]$Executable = 'target/release-fast/minecraft_style_voxel_prototype.exe',
    [int]$TimeoutSeconds = 360,
    [switch]$GeometryControl
)
$ErrorActionPreference = 'Stop'
$repo = Split-Path $PSScriptRoot -Parent
$source = if ([IO.Path]::IsPathRooted($Executable)) { $Executable } else { Join-Path $repo $Executable }
$root = Join-Path $repo ('target/thermoelectric-review/' + (Get-Date -Format 'yyyyMMdd-HHmmss-fff'))
New-Item -ItemType Directory -Path $root | Out-Null
$candidate = Join-Path $root 'candidate.exe'
Copy-Item -LiteralPath (Resolve-Path -LiteralPath $source).Path -Destination $candidate
(Get-FileHash -LiteralPath $candidate).Hash | Set-Content -LiteralPath (Join-Path $root 'candidate.sha256')
$environment = @('VOXEL_SAVE_DIR', 'VOXEL_CAPTURE_DIR', 'VOXEL_INDUSTRIAL_REVIEW', 'VOXEL_REVIEW_SKIP_EDIT_PROXIES', 'VOXEL_REVIEW_UNCACHED_FACTORY_MODELS')
$prior = @{}
foreach ($name in $environment) { $prior[$name] = [Environment]::GetEnvironmentVariable($name) }
try {
    $env:VOXEL_SAVE_DIR = Join-Path $root 'saves'
    $env:VOXEL_CAPTURE_DIR = $root
    $env:VOXEL_REVIEW_SKIP_EDIT_PROXIES = '1'
    if ($GeometryControl) { $env:VOXEL_REVIEW_UNCACHED_FACTORY_MODELS = '1' }
    $arguments = @('--benchmark-world=superflat', '--benchmark-scale=1', '--benchmark-motion=static',
        '--benchmark-width=1920', '--benchmark-height=1080', '--benchmark-view-chunks=6',
        '--benchmark-warmup=1', "--benchmark-duration=$TimeoutSeconds", '--benchmark-review-time=0.5',
        '--benchmark-weather=clear', '--benchmark-physics')
    Write-Output "Thermoelectric review at $root"
    foreach ($pass in @('build', 'reload')) {
        $runArguments = $arguments
        if ($pass -eq 'reload') {
            $env:VOXEL_INDUSTRIAL_REVIEW = 'thermoelectric-reload'
            $runArguments += '--benchmark-saved-world'
            $marker = '[thermoelectric] PASS reloaded-away'
        } else {
            $env:VOXEL_INDUSTRIAL_REVIEW = 'thermoelectric'
            $marker = '[thermoelectric] PASS saved-away'
        }
        $process = @{
            FilePath = $candidate
            ArgumentList = $runArguments
            WorkingDirectory = $repo
            WindowStyle = 'Hidden'
            PassThru = $true
            RedirectStandardOutput = Join-Path $root "$pass.stdout.log"
            RedirectStandardError = Join-Path $root "$pass.stderr.log"
        }
        $game = Start-Process @process
        $null = $game.Handle
        if ($GeometryControl) {
            $timer = [Diagnostics.Stopwatch]::StartNew()
            $measured = $false
            do {
                $exited = $game.WaitForExit(250)
                $measured = Select-String -LiteralPath $process.RedirectStandardOutput -SimpleMatch '[thermoelectric] perf near' -Quiet
            } until ($exited -or $measured -or $timer.Elapsed.TotalSeconds -ge $TimeoutSeconds)
            if (!$exited) { $game.Kill(); $game.WaitForExit() }
            Select-String -LiteralPath $process.RedirectStandardOutput -Pattern '\[thermoelectric\].*(steady_seconds|scene near|perf near)' | ForEach-Object { $_.Line }
            if (!$measured) { throw "Geometry control did not measure full load. Logs at $root" }
            break
        }
        if (!$game.WaitForExit($TimeoutSeconds * 1000)) {
            $game.Kill()
            $game.WaitForExit()
            throw "Thermoelectric $pass timed out. Logs at $root"
        }
        Select-String -LiteralPath $process.RedirectStandardOutput -SimpleMatch '[thermoelectric]' | ForEach-Object { $_.Line }
        if ($game.ExitCode -ne 0 -or !(Select-String -LiteralPath $process.RedirectStandardOutput -SimpleMatch $marker -Quiet)) {
            Get-Content -LiteralPath $process.RedirectStandardError -Tail 15
            throw "Thermoelectric $pass failed. Logs at $root"
        }
    }
} finally {
    foreach ($name in $environment) { [Environment]::SetEnvironmentVariable($name, $prior[$name]) }
}
