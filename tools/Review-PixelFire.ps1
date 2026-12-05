param(
    [Parameter(Mandatory)][string]$Executable,
    [ValidateSet('baseline','embers','tongues','volume')][string[]]$Style = @('baseline','volume'),
    [switch]$Approach,
    [switch]$NoFrames,
    [string]$BaseShader,
    [string]$VolumeOverrides
)

$ErrorActionPreference = 'Stop'
$repo = (Resolve-Path -LiteralPath (Join-Path $PSScriptRoot '..')).Path
$exe = (Resolve-Path -LiteralPath $Executable).Path
$source = Join-Path $repo 'crates/app/src/shaders/fluid_surface_shared.wgsl'
$stage = Join-Path $repo ('target/pixel-fire-review/' + [DateTime]::UtcNow.ToString('yyyyMMdd-HHmmss-fff'))
$reference = Get-Content -LiteralPath $source -Raw
$fire = '(?ms)^// ---- Fire .*?(?=^// ---- Smoke and steam )'
if ($BaseShader) {
    # Reuse a fluid library captured with this executable while the shared
    # shader interfaces evolve. Replace only the Fire section.
    $compatible = Get-Content -LiteralPath $BaseShader -Raw
    $section = [regex]::Match($reference, $fire)
    if (!$section.Success -or ![regex]::IsMatch($compatible, $fire)) { throw 'Could not isolate the Fire section.' }
    $reference = [regex]::Replace($compatible, $fire, { param($m) $section.Value })
}
$setting = 'const PIXEL_FIRE_STYLE: u32 = 0u;'
if (!$reference.Contains($setting)) { throw 'Could not find the default pixel fire style.' }

$profiles = @{baseline=0; embers=1; tongues=2}
$argsList = @(
    '--benchmark', '--benchmark-world=superflat', '--benchmark-seed=2738958700',
    '--benchmark-terrain-camera=0,0,3,0.65,-0.10', '--benchmark-motion=static',
    '--benchmark-review-time=0.42', '--benchmark-weather=clear',
    '--benchmark-width=1280', '--benchmark-height=720', '--benchmark-view-chunks=4',
    '--benchmark-warmup=15', '--benchmark-duration=6'
)
if (!$NoFrames) {
    $argsList += @('--benchmark-capture-frames', '--benchmark-capture-interval=0.5')
}
if ($Approach) { $argsList += '--benchmark-terrain-approach=10,1' }
$environment = @{
    VOXEL_REVIEW_FLUIDS='12'; VOXEL_REVIEW_INPUT_ISOLATED='1'
    VOXEL_HORIZON_RANGE_M='512'; VOXEL_HORIZON_WORKERS='2'; VOXEL_HORIZON_TREE_WORKERS='2'
    VOXEL_CACHE_DIR=(Join-Path $repo 'target/pixel-fire-review/cache')
}
$keys = @($environment.Keys) + @('VOXEL_SHADER_DEV_DIR','VOXEL_REVIEW_LEGACY_FIRE','VOXEL_SAVE_DIR','VOXEL_CAPTURE_DIR')
$prior = @{}
foreach ($key in $keys) { $prior[$key] = [Environment]::GetEnvironmentVariable($key) }
try {
    foreach ($key in $environment.Keys) { [Environment]::SetEnvironmentVariable($key, $environment[$key]) }
    foreach ($name in ($Style | Select-Object -Unique)) {
        $folder = Join-Path $stage $name
        New-Item -ItemType Directory -Path $folder -Force | Out-Null
        $env:VOXEL_REVIEW_LEGACY_FIRE = if ($name -eq 'volume') { $null } else { '1' }
        $env:VOXEL_SHADER_DEV_DIR = $null
        $overrideHash = $null
        $worldOverrideHash = $null
        if ($VolumeOverrides -and $name -in @('baseline','volume')) {
            $env:VOXEL_SHADER_DEV_DIR = (Resolve-Path -LiteralPath $VolumeOverrides).Path
            $worldOverrideHash = (Get-FileHash -LiteralPath (Join-Path $env:VOXEL_SHADER_DEV_DIR 'shaders/world_shader.wgsl')).Hash
            $fluidOverride = Join-Path $env:VOXEL_SHADER_DEV_DIR 'shaders/fluid_surface_shared.wgsl'
            if (Test-Path -LiteralPath $fluidOverride) { $overrideHash = (Get-FileHash -LiteralPath $fluidOverride).Hash }
        }
        if ($name -in @('embers','tongues')) {
            $override = Join-Path $folder 'shaders/fluid_surface_shared.wgsl'
            New-Item -ItemType Directory -Path (Split-Path $override) -Force | Out-Null
            $reference.Replace($setting, "const PIXEL_FIRE_STYLE: u32 = $($profiles[$name])u;") |
                Set-Content -LiteralPath $override -NoNewline
            $env:VOXEL_SHADER_DEV_DIR = $folder
            $overrideHash = (Get-FileHash -LiteralPath $override).Hash
        }
        $env:VOXEL_SAVE_DIR = Join-Path $folder 'scratch'
        $env:VOXEL_CAPTURE_DIR = if ($NoFrames) { $null } else { Join-Path $folder 'frames' }
        [ordered]@{
            style=$name; executable=$exe; binary_sha256=(Get-FileHash -LiteralPath $exe).Hash
            fluid_override_sha256=$overrideHash; world_override_sha256=$worldOverrideHash
            legacy_mesh=($name -ne 'volume')
            arguments=$argsList; environment=$environment
        } | ConvertTo-Json -Depth 4 | Set-Content -LiteralPath (Join-Path $folder 'manifest.json')
        $process = Start-Process -FilePath $exe -ArgumentList $argsList -WorkingDirectory $repo -WindowStyle Hidden -PassThru `
            -RedirectStandardOutput (Join-Path $folder 'engine.log') -RedirectStandardError (Join-Path $folder 'engine.err')
        while (!$process.WaitForExit(1000)) {}
        $captured = !$NoFrames -and (Get-ChildItem -LiteralPath $env:VOXEL_CAPTURE_DIR -Filter 'bench-*.png' -File -ErrorAction SilentlyContinue | Select-Object -First 1)
        if ($process.ExitCode -ne 0 -or (!$NoFrames -and !$captured)) {
            throw "$name did not complete. See $folder."
        }
        Write-Output $folder
    }
} finally {
    foreach ($key in $keys) { [Environment]::SetEnvironmentVariable($key, $prior[$key]) }
}
