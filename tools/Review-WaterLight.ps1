param(
    [Parameter(Mandatory)][string]$Executable,
    [Parameter(Mandatory)][string]$ShaderDirectory,
    [Parameter(Mandatory)][string]$OutputDirectory,
    [string]$Camera = '-296,76,-509.2,-2.27,-0.37',
    [string]$World = 'hills',
    [int]$Generator = 25,
    [string]$Seed = '2738958700',
    [string]$Weather = 'clear',
    [double]$Time = 0.47,
    [int]$Width = 1920,
    [int]$Height = 1080,
    [int]$Warmup = 15,
    [int]$Duration = 8,
    [double]$CaptureInterval = 1,
    [ValidateRange(2,4)][int]$CloudDivisor = 2,
    [ValidateRange(0,1000)][int]$TargetFps = 0,
    [switch]$Animate,
    [switch]$TraceFrames,
    [switch]$NoFrames
)
$ErrorActionPreference = 'Stop'
if ($TargetFps -gt 0 -and (!$NoFrames -or $Duration -lt 60)) {
    throw 'Frame-budget acceptance requires -NoFrames and at least 60 measured seconds.'
}
$repo = (Resolve-Path (Join-Path $PSScriptRoot '..')).Path
$exe = (Resolve-Path -LiteralPath $Executable).Path
$shaders = (Resolve-Path -LiteralPath $ShaderDirectory).Path
$output = [IO.Path]::GetFullPath($OutputDirectory)
if (Test-Path -LiteralPath (Join-Path $output 'manifest.json')) { throw 'Choose a new output directory to preserve prior evidence.' }
New-Item -ItemType Directory -Force -Path $output | Out-Null
$arguments = @('--benchmark', "--benchmark-width=$Width", "--benchmark-height=$Height",
    '--benchmark-view-chunks=5', "--benchmark-cloud-divisor=$CloudDivisor", '--benchmark-render-scale=100', "--benchmark-weather=$Weather",
    "--benchmark-warmup=$Warmup", "--benchmark-duration=$Duration",
    "--benchmark-world=$World", "--benchmark-generator-version=$Generator", "--benchmark-seed=$Seed",
    "--benchmark-review-time=$Time", "--benchmark-terrain-camera=$Camera", '--benchmark-motion=static')
if (!$Animate) { $arguments += '--benchmark-sky-time=12' }
if (!$NoFrames) { $arguments += @('--benchmark-capture-frames', "--benchmark-capture-interval=$CaptureInterval") }
$environment = @{
    VOXEL_SHADER_DEV_DIR=$shaders; VOXEL_SAVE_DIR=(Join-Path $output 'scratch')
    VOXEL_CAPTURE_DIR=(Join-Path $output 'frames'); VOXEL_REVIEW_INPUT_ISOLATED='1'
    VOXEL_HORIZON_RANGE_M='512'; VOXEL_HORIZON_WORKERS='2'; VOXEL_HORIZON_TREE_WORKERS='2'
    VOXEL_CACHE_DIR=(Join-Path $repo 'target/caustics-light-review-20261116/cache')
    VOXEL_PRESET=$null; VOXEL_REVIEW_SKIP_CLOUDS=$null
    VOXEL_REVIEW_SKIP_HORIZON=$null; VOXEL_REVIEW_SKIP_HORIZON_WORK=$null
    VOXEL_ROUTE_TIMING=$(if ($TraceFrames) { '1' } else { $null })
    # Periodic stdout/memory diagnostics ran after presentation and stalled
    # the next frame on redirected output. Keep the asynchronous frame trace
    # and final summary instead of measuring the logger's blocking writes.
    VOXEL_BENCHMARK_PROFILE_LOG=$(if ($NoFrames) { '0' } else { '1' })
    VOXEL_BENCHMARK_QUIET_INPUT='1'
}
# The native summary writes frames.csv here even without screenshot flags.
# Keep timing evidence; -NoFrames still performs no image readback.
if ($NoFrames) { $environment.VOXEL_CAPTURE_DIR = Join-Path $output 'metrics' }
$hashes = @{}
Get-ChildItem (Join-Path $shaders 'shaders') -Filter '*.wgsl' | ForEach-Object {
    $hashes[$_.Name] = (Get-FileHash -LiteralPath $_.FullName).Hash
}
[ordered]@{executable=$exe; binary_sha256=(Get-FileHash -LiteralPath $exe).Hash;
    shaders=$hashes; arguments=$arguments; environment=$environment; timing_only=[bool]$NoFrames} |
    ConvertTo-Json -Depth 5 | Set-Content (Join-Path $output 'manifest.json')
$previous = @{}
try {
    foreach ($key in $environment.Keys) {
        $previous[$key] = [Environment]::GetEnvironmentVariable($key)
        [Environment]::SetEnvironmentVariable($key, $environment[$key])
    }
    $process = Start-Process -FilePath $exe -ArgumentList $arguments -WorkingDirectory $repo -WindowStyle Hidden -PassThru `
        -RedirectStandardOutput (Join-Path $output 'engine.log') -RedirectStandardError (Join-Path $output 'engine.err')
    $process.WaitForExit()
    if ($process.ExitCode -ne 0) { throw "Renderer exited with $($process.ExitCode): $output" }
    $log = Get-Content (Join-Path $output 'engine.log')
    if (!($log | Select-String '^\[benchmark\] avg_fps=')) {
        throw "Renderer did not finish its measurement: $output"
    }
    $cloudLine = $log | Select-String '^\[benchmark\] cloud_divisor=(\d+)'
    if (!$cloudLine) { throw "Renderer did not report effective cloud quality: $output" }
    $effectiveDivisor = [int]$cloudLine.Matches[0].Groups[1].Value
    [ordered]@{requested_cloud_divisor=$CloudDivisor; effective_cloud_divisor=$effectiveDivisor;
        requested_scene_scale_percent=100; adaptive_quality=$false} |
        ConvertTo-Json | Set-Content (Join-Path $output 'quality.json')
    if ($effectiveDivisor -gt $CloudDivisor) {
        throw "Renderer reduced cloud quality; inspect quality.json before accepting this review: $output"
    }
    $log | Select-String '^\[benchmark\] (avg_fps=|gpu_samples=|gpu_avg_ms|adapter|cpu_)'
    if (!$NoFrames -and !(Get-ChildItem (Join-Path $output 'frames') -Filter 'bench-*.png' -ErrorAction SilentlyContinue)) {
        throw "No completed captures: $output"
    }
    if ($TargetFps -gt 0) {
        & node (Join-Path $PSScriptRoot 'axiom-dev/frame-budget.mjs') `
            (Join-Path $environment.VOXEL_CAPTURE_DIR 'frames.csv') --fps $TargetFps `
            --output (Join-Path $output 'frame-budget.json') --require
        if ($LASTEXITCODE -ne 0) { throw "Frame-budget acceptance failed: $output/frame-budget.json" }
    }
} finally {
    foreach ($key in $previous.Keys) { [Environment]::SetEnvironmentVariable($key, $previous[$key]) }
}
