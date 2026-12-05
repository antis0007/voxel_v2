param(
    [string]$Executable = 'target/release-fast/minecraft_style_voxel_prototype.exe',
    [string]$Label = (Get-Date -Format 'yyyyMMdd-HHmmss')
)

$ErrorActionPreference = 'Stop'
if ($Label -notmatch '^[A-Za-z0-9_-]+$') { throw 'Use an alphanumeric review label.' }
$repo = Split-Path $PSScriptRoot -Parent
if (![IO.Path]::IsPathRooted($Executable)) { $Executable = Join-Path $repo $Executable }
$exe = (Resolve-Path -LiteralPath $Executable).Path
$root = Join-Path $repo "target/bin-review/$Label"
if (Test-Path -LiteralPath $root) { throw "Review already exists: $root" }
New-Item -ItemType Directory -Path $root | Out-Null
$argsList = @('--benchmark-torch-review', '--benchmark-world=superflat', '--benchmark-generator-version=37',
    '--benchmark-scale=1', '--benchmark-weather=clear', '--benchmark-view-chunks=4',
    '--benchmark-width=1280', '--benchmark-height=720', '--benchmark-warmup=4', '--benchmark-duration=10')
$variables = @{
    VOXEL_TORCH_REVIEW_MODE = 'bin'
    VOXEL_CAPTURE_DIR = $root
    VOXEL_SAVE_DIR = Join-Path $root 'isolated-saves'
    VOXEL_CACHE_DIR = Join-Path $root 'cache'
    VOXEL_BENCHMARK_QUIET_INPUT = '1'
}
$original = @{}
$stdout = Join-Path $root 'stdout.log'
$stderr = Join-Path $root 'stderr.log'
$exeHash = (Get-FileHash -LiteralPath $exe).Hash
try {
    foreach ($name in $variables.Keys) {
        $original[$name] = [Environment]::GetEnvironmentVariable($name)
        [Environment]::SetEnvironmentVariable($name, $variables[$name])
    }
    $launch = @{
        FilePath = $exe; ArgumentList = $argsList; WorkingDirectory = $repo; WindowStyle = 'Hidden'
        PassThru = $true; RedirectStandardOutput = $stdout; RedirectStandardError = $stderr
    }
    $game = Start-Process @launch
    $null = $game.Handle
    $game.WaitForExit()
    $observations = @(Get-Content -LiteralPath $stdout | Where-Object { $_.StartsWith('[bin-review] ') })
    $failures = @(Get-Content -LiteralPath $stderr | Where-Object { $_.StartsWith('[bin-review] FAIL ') })
    $steps = @('start', 'withdrawn', 'deposited', 'ejected', 'ejection-off', 'ready-to-save', 'reloaded')
    $missing = @($steps | Where-Object {
        $step = $_
        !($observations | Where-Object { $_.StartsWith("[bin-review] $step bin=") })
    })
    $captures = @(Get-ChildItem -LiteralPath $root -Filter '*.png' | ForEach-Object Name)
    $soloPassed = (
        ($game.ExitCode -eq 0) -and ($observations -contains '[bin-review] PASS') -and
        ($failures.Count -eq 0) -and ($missing.Count -eq 0) -and ($captures.Count -gt 0) -and
        ($observations -contains '[bin-review] inventory-crafting pack=36 recipe_batch=4 grid_batch=4 remaining_grid_batches=1') -and
        ($observations -contains '[bin-review] inventory-reloaded pack=36 extra_slot_locked=true') -and
        ($exeHash -eq (Get-FileHash -LiteralPath $exe).Hash)
    )
    $reloadArgs = @('--benchmark-saved-world', '--benchmark-world=superflat', '--benchmark-generator-version=37',
        '--benchmark-scale=1', '--benchmark-capture-hud', '--benchmark-review-time=0.5',
        '--benchmark-view-chunks=4', '--benchmark-width=1280', '--benchmark-height=720',
        '--benchmark-warmup=3', '--benchmark-duration=5')
    $reloadedInFreshGame = $false
    if ($soloPassed) {
        $observations
        'Opening the checkpoint in a fresh game process.'
        $env:VOXEL_TORCH_REVIEW_MODE = $null
        $launch.ArgumentList = $reloadArgs
        $launch.RedirectStandardOutput = Join-Path $root 'reload-stdout.log'
        $launch.RedirectStandardError = Join-Path $root 'reload-stderr.log'
        $reload = Start-Process @launch
        $null = $reload.Handle
        $reload.WaitForExit()
        $reloadedInFreshGame = (
            ($reload.ExitCode -eq 0) -and
            (Test-Path -LiteralPath (Join-Path $root 'saved-world.png') -PathType Leaf) -and
            [bool](Select-String -LiteralPath $launch.RedirectStandardOutput -SimpleMatch '[saved-scene]' -Quiet)
        )
    }
    $passed = $soloPassed -and $reloadedInFreshGame -and ($exeHash -eq (Get-FileHash -LiteralPath $exe).Hash)
    [ordered]@{
        parityId = 'A13-13'
        passed = $passed
        checkedAt = [DateTimeOffset]::UtcNow.ToString('o')
        executable = $exe
        executableSha256 = $exeHash
        arguments = $argsList
        reloadArguments = $reloadArgs
        soloPassed = $soloPassed
        soloExitCode = $game.ExitCode
        reloadedInFreshGame = $reloadedInFreshGame
        input = 'Scripted secondary and sneak edges through the rendered solo game loop'
        observations = $observations
        failures = $failures
        missingObservations = $missing
        captures = @(Get-ChildItem -LiteralPath $root -Filter '*.png' | ForEach-Object Name)
    } | ConvertTo-Json -Depth 4 | Set-Content -LiteralPath (Join-Path $root 'receipt.json')
    if (!$passed) {
        if (!$soloPassed) { $observations }
        $failures
        throw "Bin replay failed. Evidence: $root"
    }
    "Evidence: $root"
} finally {
    foreach ($name in $original.Keys) {
        [Environment]::SetEnvironmentVariable($name, $original[$name])
    }
}
