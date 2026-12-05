param(
    [Parameter(Mandatory)][string]$Executable,
    [Parameter(Mandatory)][ValidatePattern('^[a-zA-Z0-9_-]+$')][string]$Label,
    [string]$Room = 'First landing',
    [ValidateSet('on','off')][string]$Culling = 'on',
    [int]$GeneratorVersion = 292,
    [int]$ViewChunks = 16,
    [int]$GpuMiB = 0,
    [int]$CpuMiB = 0,
    [int]$Warmup = 30,
    [int]$Seconds = 12,
    [int]$MaxWallSeconds = 300,
    [ValidateSet('on','off')][string]$ProfileLogs = 'off',
    [switch]$Diagnostic,
    [switch]$TraceCulling,
    [switch]$Capture,
    [switch]$Motion,
    [switch]$Sweep
)
$ErrorActionPreference = 'Stop'
$repo = Split-Path $PSScriptRoot -Parent
$exe = (Resolve-Path -LiteralPath $Executable).Path
$root = Join-Path $repo "target/cave-visibility-review/$Label"
if (Test-Path -LiteralPath $root) { throw "Evidence already exists: $root" }
function OtherRenderers([int]$OwnedPid = 0) {
    @(Get-Process -ErrorAction SilentlyContinue | Where-Object {
        $_.Id -ne $OwnedPid -and $_.ProcessName -match 'minecraft_style_voxel|cave-review|^before$|^after$|^rustc$'
    })
}
if (-not ($Capture -or $Diagnostic) -and (OtherRenderers).Count) { throw 'Another renderer or compiler is active; leave it running and retry later.' }
# A restricted shell can list itself but cannot see other tool sessions. A
# nonempty Get-Process result therefore does not establish host isolation.
$processAuditAvailable = $false
try { $processAuditAvailable = $null -ne (Get-CimInstance Win32_Process -Filter "ProcessId = $PID" -ErrorAction Stop) } catch {}
New-Item -ItemType Directory -Path $root | Out-Null
$arguments = @('--benchmark','--benchmark-world=hills','--benchmark-seed=2738958700',
    "--benchmark-generator-version=$GeneratorVersion",'--benchmark-scale=1',
    '--benchmark-motion=cloud-review','--benchmark-weather=clear','--benchmark-review-time=0.5',
    '--benchmark-width=1920','--benchmark-height=1080','--benchmark-render-scale=100',
    "--benchmark-view-chunks=$ViewChunks","--benchmark-warmup=$Warmup","--benchmark-duration=$Seconds")
if ($Capture) { $arguments += @('--benchmark-capture-frames','--benchmark-capture-interval=2') }
if ($GpuMiB -gt 0) { $arguments += "--benchmark-gpu-mib=$GpuMiB" }
if ($CpuMiB -gt 0) { $arguments += "--benchmark-cpu-mib=$CpuMiB" }
$previous = @{}
Get-ChildItem Env:VOXEL_* | ForEach-Object {
    $previous[$_.Name] = $_.Value
    Remove-Item -LiteralPath "Env:$($_.Name)"
}
$process = $null
try {
    $env:VOXEL_SAVE_DIR = Join-Path $root 'generated-world'
    $env:VOXEL_CAPTURE_DIR = $root
    $env:VOXEL_CACHE_DIR = Join-Path $repo 'target/cave-visibility-review/driver-cache'
    $env:VOXEL_REVIEW_DUNGEON = if ($Sweep) { "undercrown-sweep:$Room" } elseif ($Motion) { "undercrown-walk:$Room" } else { "undercrown:$Room" }
    $env:VOXEL_CAVE_CULL = if ($Culling -eq 'on') { '1' } else { '0' }
    $env:VOXEL_ROUTE_TIMING = '1'
    $env:VOXEL_BENCHMARK_PROFILE_LOG = if ($ProfileLogs -eq 'on') { '1' } else { '0' }
    # Tracing is diagnostic work, excluded from performance runs.
    if ($TraceCulling) { $env:VOXEL_CAVE_TRACE = '1' }
    [ordered]@{sha256=(Get-FileHash -LiteralPath $exe).Hash; executable=$exe; arguments=$arguments;
        room=$Room; culling=$Culling; capture_readback=[bool]$Capture;diagnostic=[bool]$Diagnostic;trace_culling=[bool]$TraceCulling;process_audit_available=$processAuditAvailable;
        environment=@{VOXEL_REVIEW_DUNGEON=$env:VOXEL_REVIEW_DUNGEON;VOXEL_CAVE_CULL=$env:VOXEL_CAVE_CULL;VOXEL_CACHE_DIR=$env:VOXEL_CACHE_DIR;
            VOXEL_ROUTE_TIMING=$env:VOXEL_ROUTE_TIMING;VOXEL_BENCHMARK_PROFILE_LOG=$env:VOXEL_BENCHMARK_PROFILE_LOG};
        utc=[DateTime]::UtcNow.ToString('o')} | ConvertTo-Json -Depth 5 | Set-Content "$root/manifest.json"
    $process = Start-Process -FilePath $exe -ArgumentList $arguments -WorkingDirectory $repo -WindowStyle Hidden -PassThru `
        -RedirectStandardOutput "$root/stdout.log" -RedirectStandardError "$root/stderr.log"
    $null = $process.Handle
    $process.Id | Set-Content "$root/pid.txt"
    $deadline = [DateTime]::UtcNow.AddSeconds($MaxWallSeconds)
    while (-not $process.WaitForExit(500)) {
        if ([DateTime]::UtcNow -gt $deadline) { throw 'Owned review exceeded its wall-time limit.' }
        if (-not ($Capture -or $Diagnostic) -and (OtherRenderers $process.Id).Count) { throw 'A peer renderer or compiler started; this timing run is invalid.' }
    }
    [ordered]@{exit_code=$process.ExitCode;pid=$process.Id} | ConvertTo-Json | Set-Content "$root/process.json"
    if ($process.ExitCode -ne 0) { throw "Review exited $($process.ExitCode): $root" }
    if (-not (Select-String -LiteralPath "$root/stdout.log" -Pattern '^\[dungeon-review\]')) { throw 'Missing cave camera receipt.' }
    if (-not (Test-Path "$root/frames.csv")) { throw 'Missing measured frames.' }
    Select-String -LiteralPath "$root/stdout.log" -Pattern '^\[benchmark\]' |
        ForEach-Object { $_.Line } | Set-Content "$root/summary.txt"
    [ordered]@{accepted_for_performance=(-not [bool]$Capture -and -not [bool]$Diagnostic -and -not [bool]$TraceCulling -and $processAuditAvailable);reason=if($Capture -or $TraceCulling){'Capture readback or culling tracing; diagnostic evidence only.'}elseif($Diagnostic){'Diagnostic run permits other workloads; not isolated performance evidence.'}elseif(-not $processAuditAvailable){'Host process inventory unavailable; timing samples are provisional and cannot establish an isolated speedup.'}else{'No competing known renderer detected; inspect streaming and hardware before interpreting timings.'}} |
        ConvertTo-Json | Set-Content "$root/acceptance.json"
    Write-Output $root
} finally {
    if ($process -and -not $process.HasExited) { $process.Kill(); $process.WaitForExit() }
    Get-ChildItem Env:VOXEL_* | ForEach-Object { Remove-Item -LiteralPath "Env:$($_.Name)" }
    foreach ($name in $previous.Keys) { [Environment]::SetEnvironmentVariable($name,$previous[$name]) }
}
