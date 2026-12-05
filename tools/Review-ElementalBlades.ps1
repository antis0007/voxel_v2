param(
    [ValidateRange(6,8)][int]$Weapon=6,
    [ValidateSet('dry','wet','immune')][string]$Target='dry',
    [string]$Label=('blade-'+(Get-Date -Format 'yyyyMMdd-HHmmss')),
    [string]$Executable='target/inferno-native/release-fast/minecraft_style_voxel_prototype.exe',
    [switch]$Show,
    [switch]$Daylight
)
$ErrorActionPreference='Stop'
$repo=Split-Path $PSScriptRoot -Parent
$exe=(Resolve-Path -LiteralPath $Executable).Path
$root=Join-Path $repo ('target/elemental-blade-review/'+$Label)
if(Test-Path -LiteralPath $root){throw "Preserve existing review: $root"}
New-Item -ItemType Directory -Path $root | Out-Null
$vars=@{
    VOXEL_REVIEW_ENEMIES='dodge';VOXEL_ENEMY_REVIEW_SCENE='blades';
    VOXEL_REVIEW_WEAPON_TIER="$Weapon";VOXEL_REVIEW_BLADE_TARGET=$Target;
    VOXEL_REVIEW_INPUT_ISOLATED='1';VOXEL_CAPTURE_DIR=$root;
    VOXEL_SAVE_DIR=(Join-Path $root 'disposable-save');VOXEL_REVIEW_HELD=$null;
    VOXEL_REVIEW_CAMERA=$null;VOXEL_REVIEW_WAND=$null;VOXEL_REVIEW_TERRAIN=$null;
}
# The enemy-review camera takes precedence over travel motion. This mode sets
# the benchmark's day clock without the terrain-camera override that eats hits.
$motion=if($Daylight){'lod-travel'}else{'static'}
$arguments=@('--benchmark-world=superflat','--benchmark-scale=1','--benchmark-generator-version=37',
    "--benchmark-motion=$motion",'--benchmark-width=1280','--benchmark-height=720',
    '--benchmark-view-chunks=4','--benchmark-warmup=3','--benchmark-duration=9',
    '--benchmark-capture-frames','--benchmark-capture-interval=0.1','--benchmark-capture-hud',
    '--benchmark-sky-time=12','--benchmark-weather=clear','--benchmark-review-time=0.5')
$previous=@{}
try{
    foreach($key in $vars.Keys){$previous[$key]=[Environment]::GetEnvironmentVariable($key);[Environment]::SetEnvironmentVariable($key,$vars[$key])}
    @{executable=$exe;sha256=(Get-FileHash -LiteralPath $exe).Hash;weapon=$Weapon;target=$Target;
        arguments=$arguments;scope='Native staged stationary warden; normal health, real ordinary melee input, hit timing, damage and elemental status. Not a general AI or multiplayer test.'} |
        ConvertTo-Json -Depth 4 | Set-Content -LiteralPath (Join-Path $root 'manifest.json')
    $process=Start-Process -FilePath $exe -ArgumentList $arguments -WorkingDirectory $repo -WindowStyle $(if($Show){'Normal'}else{'Hidden'}) -PassThru `
        -RedirectStandardOutput (Join-Path $root 'stdout.log') -RedirectStandardError (Join-Path $root 'stderr.log')
    $process.Id | Set-Content -LiteralPath (Join-Path $root 'pid.txt')
    Write-Output "Review PID $($process.Id): $root"
}finally{foreach($key in $previous.Keys){[Environment]::SetEnvironmentVariable($key,$previous[$key])}}
