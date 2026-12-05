param(
    [ValidateSet('daylight','clouds','water','materials','canopy','cave','motion','sky-ref')]
    [string]$Case = 'daylight',
    [string]$Label = 'candidate',
    # sky-ref only: S1..S8 or 'all'. Shots match docs/art/SKY_REFERENCE_20261126.md.
    [string]$Shot = '',
    [ValidateSet('hills','superflat','ridged')][string]$World = 'hills',
    [int]$Width = 2560,
    [int]$Height = 1440,
    [int]$Seconds = 40,
    [ValidateRange(0.02,20)] [double]$CaptureHz = 0.2,
    [string]$DebugView = '',
    [switch]$Resize,
    [switch]$HideHud,
    [switch]$LiveClock,
    [switch]$AllowBusy,
    [string]$CameraPose = '',
    [ValidateRange(0,1)] [double]$TimeOfDay = 0.5,
    [string]$Executable = 'target/release-fast/minecraft_style_voxel_prototype.exe',
    # 6 keeps old evidence comparable; draw-cost measurements use the game default, 28.
    [ValidateRange(4,64)] [int]$ViewChunks = 6,
    # Extra renderer flags for A/B runs, e.g. -ExtraArgs '--benchmark-no-multidraw'.
    [string[]]$ExtraArgs = @(),
    # Environment for this run only, e.g. -RunEnv 'VOXEL_SUBLIME=0' for an A/B off side.
    [string[]]$RunEnv = @(),
    # Peers edit the shared tree constantly. Record newer sources in the manifest and
    # warn instead of refusing; the exe snapshot still names exactly what ran.
    [switch]$AllowStale,
    # A full disk crashes the renderer mid-capture (os error 112 -> exit 101).
    [double]$MinFreeGB = 2
)
$ErrorActionPreference = 'Stop'
$repo = Split-Path $PSScriptRoot -Parent
Set-Location -LiteralPath $repo
# Sky reference shots. Sun height is 0.972*sin((t-0.25)*tau) and it sets toward -x, so a
# camera yaw of -1.806 faces the sunset. Pose is 'x,z,clearance,yaw,pitch'.
$skyShots = [ordered]@{
    S1 = @{ name='dusk-bands';     time=0.7614; weather='partly';   air='continental'; pose='0,0,260,-1.806,0.06' }
    S2 = @{ name='blue-hour';      time=0.7657; weather='clear';    air='clean';       pose='0,0,260,-1.806,0.06' }
    S3 = @{ name='golden-away';    time=0.7329; weather='clear';    air='humid';       pose='0,0,90,-0.235,0.10' }
    S4 = @{ name='sun-in-haze';    time=0.7443; weather='partly';   air='humid';       pose='0,0,260,-1.806,0.06' }
    S5 = @{ name='red-disc';       time=0.7500; weather='clear';    air='clean';       pose='0,0,260,-1.806,0.04' }
    S6 = @{ name='overcast';       time=0.70;   weather='overcast'; air='continental'; pose='0,0,90,-1.806,0.15' }
    S7 = @{ name='moon-veil';      time=0.02;   weather='partly';   air='clean';       pose='0,0,90,1.336,1.25' }
    S8 = @{ name='high-afterglow'; time=0.7614; weather='partly';   air='clean';       pose='0,0,90,-1.806,0.45' }
}
$weather = 'partly'
$cloudDivisor = 3
$caseTag = $Case
if ($Case -eq 'sky-ref') {
    if ($Shot -eq 'all') {
        foreach ($id in $skyShots.Keys) {
            & $PSCommandPath -Case sky-ref -Shot $id -Label $Label -World $World -Width $Width -Height $Height -Seconds $Seconds `
                -CaptureHz $CaptureHz -DebugView $DebugView -HideHud -AllowBusy:$AllowBusy -AllowStale:$AllowStale `
                -Executable $Executable -ViewChunks $ViewChunks -ExtraArgs $ExtraArgs -RunEnv $RunEnv -MinFreeGB $MinFreeGB
        }
        return
    }
    if (-not $skyShots.Contains($Shot)) { throw "-Case sky-ref needs -Shot S1..S8 or all (got '$Shot')" }
    $sky = $skyShots[$Shot]
    $TimeOfDay = $sky.time; $weather = $sky.weather; $cloudDivisor = 2; $HideHud = $true
    if (-not $CameraPose) { $CameraPose = $sky.pose }
    # Shot defaults first, so an explicit -RunEnv still wins.
    $RunEnv = @("VOXEL_SKY_AIR=$($sky.air)", 'VOXEL_SUBLIME=0') + $RunEnv
    $caseTag = "sky-ref-$Shot-$($sky.name)"
}
$exe = (Resolve-Path -LiteralPath $Executable).Path
# A capture taken while cargo/rustc run is a timing baseline polluted by the build.
$busy = Get-Process -Name cargo, rustc -ErrorAction SilentlyContinue
if ($busy -and -not $AllowBusy) { throw "Build activity running ($($busy.Name -join ', ')); wait for it to finish, then capture." }
# A stale exe silently measures old code. Cargo's dep-info lists exactly the files the exe
# was built from (cfg(test) modules and unused crates excluded, include_bytes assets included).
$depInfo = [IO.Path]::ChangeExtension($exe, '.d')
if (-not (Test-Path -LiteralPath $depInfo)) { throw "No dep-info at $depInfo; rebuild with: cargo build --profile release-fast" }
$depText = (Get-Content -Raw -LiteralPath $depInfo) -replace '\\ ', [char]0
$depList = $depText.Substring($depText.IndexOf(': ') + 2) -split '\s+' |
    Where-Object { $_ } | ForEach-Object { $_ -replace [char]0, ' ' }
$newestSource = $depList | Where-Object { Test-Path -LiteralPath $_ -PathType Leaf } | Get-Item |
    Sort-Object LastWriteTime -Descending | Select-Object -First 1
$exeTime = (Get-Item -LiteralPath $exe).LastWriteTime
$staleSources = @()
if ($exeTime -lt $newestSource.LastWriteTime) {
    $staleSources = @($depList | Where-Object { Test-Path -LiteralPath $_ -PathType Leaf } | Get-Item |
        Where-Object { $_.LastWriteTime -gt $exeTime } | Sort-Object LastWriteTime -Descending |
        Select-Object -First 8 | ForEach-Object { $_.FullName })
    if (-not $AllowStale) {
        throw "Executable is older than $($newestSource.FullName); rebuild with: tools/Build-ReviewExe.ps1 (or pass -AllowStale when the newer edits are a peer's, not yours)"
    }
    Write-Warning "Executable predates $($staleSources.Count)+ source edits (first: $($staleSources[0])); recorded in manifest.json"
}
$drive = Get-PSDrive -Name ((Resolve-Path -LiteralPath $repo).Path.Substring(0, 1))
$freeGB = [Math]::Round($drive.Free / 1GB, 1)
if ($freeGB -lt $MinFreeGB) {
    throw "Only $freeGB GB free on $($drive.Name):; captures and saves fail mid-run below ~$MinFreeGB GB. target/*/incremental is safe to delete."
}
# Run a content-addressed copy: captures never lock the build output (peers can rebuild
# while this runs) and a rebuild mid-capture cannot change what is measured.
$exeHash = (Get-FileHash -LiteralPath $exe -Algorithm SHA256).Hash
$snapshotDir = Join-Path $repo 'target/visual-direction/_exe'
New-Item -ItemType Directory -Path $snapshotDir -Force | Out-Null
$snapshot = Join-Path $snapshotDir "$($exeHash.Substring(0, 16)).exe"
if (-not (Test-Path -LiteralPath $snapshot)) { Copy-Item -LiteralPath $exe -Destination $snapshot }
$root = Join-Path $repo "target/visual-direction/$Label/$caseTag-$Width-$Height"
if ($DebugView) { $root += "-$DebugView" }
if (Test-Path -LiteralPath $root) { throw "Preserve existing evidence: choose a new Label ($root)." }
New-Item -ItemType Directory -Path $root -Force | Out-Null
# Record which code produced the evidence. The tree is usually dirty, so hash the diff too.
# Windows PowerShell 5 turns native stderr (git's CRLF warnings) into terminating errors
# under 'Stop' when the caller redirects stderr, so git runs under 'Continue'.
$ErrorActionPreference = 'Continue'
$gitHead = (git rev-parse HEAD 2>$null).Trim()
$gitStatus = (git status --porcelain 2>$null) -join "`n"
$gitDiff = (git -c core.safecrlf=false diff HEAD 2>$null) -join "`n"
$ErrorActionPreference = 'Stop'
$stateBytes = [Text.Encoding]::UTF8.GetBytes("$gitStatus`n---`n$gitDiff")
$stateHash = [BitConverter]::ToString([Security.Cryptography.SHA256]::Create().ComputeHash($stateBytes)).Replace('-', '')
$argsList = @("--benchmark-world=$World",'--benchmark-seed=2738958700',
    "--benchmark-weather=$weather","--benchmark-review-time=$($TimeOfDay.ToString([Globalization.CultureInfo]::InvariantCulture))",
    "--benchmark-view-chunks=$ViewChunks","--benchmark-cloud-divisor=$cloudDivisor","--benchmark-width=$Width","--benchmark-height=$Height",
    '--benchmark-warmup=8',"--benchmark-duration=$Seconds",'--benchmark-capture-frames')
if (-not $HideHud) { $argsList += '--benchmark-capture-hud' }
if (-not $LiveClock) { $argsList += '--benchmark-sky-time=12' }
$interval = (1.0 / $CaptureHz).ToString('0.####', [Globalization.CultureInfo]::InvariantCulture)
$argsList += "--benchmark-capture-interval=$interval"
if ($Resize) { $argsList += '--benchmark-resize-review' }
$argsList += $ExtraArgs
$camera = '0,0,5,0,0.16'
switch ($Case) {
    'clouds' { $camera = '0,0,8,0,0.28' }
    'water' { $camera = '0,0,5,0,-0.20' }
    'materials' { $camera = '0,0,5,0,-0.20' }
    'canopy' { $camera = '44,35,7,-1.0,0.14' }
    # Existing native review scene includes the single-light cave.
    'cave' { $argsList += '--benchmark-torch-review' }
    'motion' { $argsList += '--benchmark-horizon-sweep' }
}
if ($CameraPose) { $camera = $CameraPose }
if ($Case -notin @('cave','motion')) { $argsList += "--benchmark-terrain-camera=$camera" }
if ($DebugView) { $argsList += "--benchmark-debug=$DebugView" }
$extraEnv = [ordered]@{}
foreach ($pair in $RunEnv) {
    $eq = $pair.IndexOf('=')
    if ($eq -lt 1) { throw "-RunEnv expects NAME=VALUE, got '$pair'" }
    $extraEnv[$pair.Substring(0, $eq)] = $pair.Substring($eq + 1)
}
$names = @('VOXEL_CAPTURE_DIR','VOXEL_REVIEW_WAND','VOXEL_REVIEW_WATER','VOXEL_REVIEW_TERRAIN') + @($extraEnv.Keys)
$previous = @{}
foreach ($name in $names) { $previous[$name] = [Environment]::GetEnvironmentVariable($name) }
try {
    $env:VOXEL_CAPTURE_DIR = $root
    $env:VOXEL_REVIEW_WAND = '2'
    $env:VOXEL_REVIEW_WATER = $null
    $env:VOXEL_REVIEW_TERRAIN = $null
    if ($Case -eq 'water') { $env:VOXEL_REVIEW_WATER = '10' }
    if ($Case -eq 'materials') { $env:VOXEL_REVIEW_TERRAIN = '10' }
    foreach ($name in $extraEnv.Keys) { [Environment]::SetEnvironmentVariable($name, $extraEnv[$name]) }
    [ordered]@{
        started_utc = [DateTime]::UtcNow.ToString('o'); executable = $exe
        executable_sha256 = $exeHash; snapshot = $snapshot
        environment = $extraEnv; stale_sources = $staleSources; free_gb = $freeGB
        git_head = $gitHead; working_tree_sha256 = $stateHash
        arguments = $argsList; camera = $camera; budget_p95_ms = 16.67
        note = 'Actual renderer; generated review scenes, not the missing reference photographs. See logs for adapter/backend and timing support.'
    } | ConvertTo-Json -Depth 5 | Set-Content -LiteralPath (Join-Path $root 'manifest.json')
    $wall = [Diagnostics.Stopwatch]::StartNew()
    $process = Start-Process -FilePath $snapshot -ArgumentList $argsList -WorkingDirectory $repo -WindowStyle Hidden -PassThru `
        -RedirectStandardOutput (Join-Path $root 'stdout.log') -RedirectStandardError (Join-Path $root 'stderr.log')
    # Retain the native handle before polling/Refresh (Windows PowerShell 5).
    $null = $process.Handle
    $peakWorking = 0L; $peakPrivate = 0L
    while (-not $process.WaitForExit(500)) {
        $process.Refresh()
        $peakWorking = [Math]::Max($peakWorking, $process.WorkingSet64)
        $peakPrivate = [Math]::Max($peakPrivate, $process.PrivateMemorySize64)
    }
    $wallSeconds = [Math]::Round($wall.Elapsed.TotalSeconds, 1)
    [ordered]@{exit_code=$process.ExitCode; peak_working_bytes=$peakWorking; peak_private_bytes=$peakPrivate; wall_seconds=$wallSeconds} |
        ConvertTo-Json | Set-Content -LiteralPath (Join-Path $root 'process.json')
    if ($null -ne $process.ExitCode -and $process.ExitCode -ne 0) {
        # Surface the cause instead of a bare exit code: panics and disk-full writes.
        $cause = @(Select-String -LiteralPath (Join-Path $root 'stderr.log'), (Join-Path $root 'stdout.log') `
            -Pattern 'panicked at|os error 112|not enough space|device lost|out of memory' -ErrorAction SilentlyContinue |
            Select-Object -First 3 | ForEach-Object { $_.Line.Trim() })
        $why = if ($cause) { ': ' + ($cause -join ' | ') } else { '' }
        throw "Renderer exited $($process.ExitCode)$why; inspect $root"
    }
    if (-not (Select-String -LiteralPath (Join-Path $root 'stdout.log') -SimpleMatch '[benchmark] avg_fps=' -Quiet)) {
        throw "Renderer did not complete its measurement; inspect $root"
    }
    # A starved run (GPU/CPU contention, hidden-window present stalls) still exits 0 with a few frames.
    # Healthy runs finish within ~4x warmup+duration (world generation precedes warmup); use the app's
    # own line, which includes per-case duration overrides.
    $planned = Select-String -LiteralPath (Join-Path $root 'stdout.log') -Pattern 'warmup_s=([\d.]+) duration_s=([\d.]+)' |
        Select-Object -First 1
    if ($planned) {
        $need = [double]$planned.Matches[0].Groups[1].Value + [double]$planned.Matches[0].Groups[2].Value
        if ($wallSeconds -gt 10 * $need) {
            throw "Renderer stalled: $wallSeconds s wall for $need s planned; frames and timings are not comparable. Rerun when the machine is idle ($root)"
        }
    }
    Write-Output "Evidence: $root"
    # Summarize-RendererReview.ps1 reads these lines from summary.txt.
    $summary = @(Select-String -LiteralPath (Join-Path $root 'stdout.log') -Pattern '\[benchmark\]' | ForEach-Object { $_.Line })
    $summary | Set-Content -LiteralPath (Join-Path $root 'summary.txt') -Encoding utf8
    $summary
} finally {
    foreach ($name in $names) { [Environment]::SetEnvironmentVariable($name, $previous[$name]) }
}
