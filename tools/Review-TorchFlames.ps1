param([string]$Label = 'torch-flames', [int]$Seconds = 8, [switch]$Show, [switch]$Ground, [double]$CaptureInterval = 0.2, [string]$ShaderDirectory = '', [string]$Executable = 'target/release-fast/minecraft_style_voxel_prototype.exe', [string]$Camera = '0.5,100,2.5,0,-0.15', [switch]$Tuning, [string]$TemperatureC = '', [string]$StyleFile = '', [ValidateSet('world','high')][string]$TorchDetail = 'world', [ValidateSet('field','bound','iron')][string]$Technology = 'field')
$ErrorActionPreference = 'Stop'
$repo = Split-Path $PSScriptRoot -Parent
$exe = (Resolve-Path -LiteralPath $Executable).Path
$root = Join-Path $repo ('target/torch-flame-review/' + $Label)
if (Test-Path -LiteralPath $root) { throw "Preserve existing captures: $root" }
New-Item -ItemType Directory -Path $root -Force | Out-Null
$vars = @{
 VOXEL_TORCH_DETAIL=$TorchDetail; VOXEL_CAPTURE_DIR=$root; VOXEL_SAVE_DIR=(Join-Path $root 'disposable-save');
 VOXEL_TORCH_REVIEW_MODE='flames'; VOXEL_REVIEW_CAMERA=$Camera;
 VOXEL_REVIEW_TORCH_TIER=@{field='0';bound='1';iron='2'}[$Technology]; VOXEL_REVIEW_HELD=@{field='torch';bound='block:BoundTorch';iron='block:IronTorch'}[$Technology]; VOXEL_REVIEW_INPUT_ISOLATED=$(if($Tuning){$null}else{'1'});
 VOXEL_FIRE_STYLE_PATH=$(if($StyleFile){(Resolve-Path -LiteralPath $StyleFile).Path}else{$null});
 VOXEL_FIRE_TUNING=$(if($Tuning){'1'}else{$null});
 VOXEL_REVIEW_FIRE_C=$(if($TemperatureC){$TemperatureC}else{$null});
 VOXEL_REVIEW_SKIP_CLOUDS=$null; VOXEL_SHADER_DEV_DIR=$(if($ShaderDirectory){(Resolve-Path -LiteralPath $ShaderDirectory).Path}else{$null});
 VOXEL_REVIEW_ENEMIES=$null; VOXEL_REVIEW_TERRAIN=$null; VOXEL_REVIEW_WATER=$null;
 VOXEL_REVIEW_DUNGEON=$null; VOXEL_REVIEW_WAND=$null
}
$argsList=@('--benchmark-torch-review','--benchmark-world=superflat','--benchmark-generator-version=37',
 '--benchmark-scale=1','--benchmark-weather=clear','--benchmark-view-chunks=4',
 '--benchmark-width=1920','--benchmark-height=1080','--benchmark-render-scale=100','--benchmark-cloud-divisor=2','--benchmark-warmup=8',
 "--benchmark-duration=$Seconds",'--benchmark-capture-frames',"--benchmark-capture-interval=$CaptureInterval")
if ($Ground) {
 $vars['VOXEL_REVIEW_FLUIDS']='12'
 $vars['VOXEL_TORCH_REVIEW_MODE']=$null
 $vars['VOXEL_REVIEW_CAMERA']=$null
 $argsList=@($argsList | Where-Object { $_ -ne '--benchmark-torch-review' }) + @('--benchmark-terrain-camera=0,0,3,0.65,-0.10','--benchmark-review-time=0.42','--benchmark-motion=static')
} else { $vars['VOXEL_REVIEW_FLUIDS']=$null }
$previous=@{}
try {
 foreach($key in $vars.Keys) {
  $previous[$key]=[Environment]::GetEnvironmentVariable($key)
  if ($null -eq $vars[$key]) { Remove-Item -LiteralPath "Env:$key" -ErrorAction SilentlyContinue }
  else { [Environment]::SetEnvironmentVariable($key,$vars[$key]) }
 }
 $hashes=@{}
 foreach($file in @('crates/app/src/mesh/torch_flame.rs','crates/app/src/mesh.rs','crates/app/src/shaders/world_shader.wgsl','crates/app/src/shaders/fluid_surface_shared.wgsl','crates/app/src/mesh/models/held_item/geometry.rs')) { $hashes[$file]=(Get-FileHash -LiteralPath (Join-Path $repo $file)).Hash }
 $stylePath = if($StyleFile){(Resolve-Path -LiteralPath $StyleFile).Path}else{Join-Path $repo 'assets/fire_style.ron'}
 @{style_path=$stylePath;style_sha256=(Get-FileHash -LiteralPath $stylePath).Hash;style_contents=(Get-Content -LiteralPath $stylePath -Raw);executable=$exe;sha256=(Get-FileHash -LiteralPath $exe).Hash;source_hashes=$hashes;arguments=$argsList;environment=$vars;scope='Native unsaved torch fixture: held, standing and wall torch; visual evidence, not hardware acceptance.'} | ConvertTo-Json -Depth 5 | Set-Content (Join-Path $root 'manifest.json')
 $style = if($Show){'Normal'}else{'Hidden'}
 $process=Start-Process -FilePath $exe -ArgumentList $argsList -WorkingDirectory $repo -WindowStyle $style -PassThru -RedirectStandardOutput (Join-Path $root 'stdout.log') -RedirectStandardError (Join-Path $root 'stderr.log')
 $process.Id | Set-Content (Join-Path $root 'pid.txt')
 Write-Output "Torch review running: PID $($process.Id), captures $root"
} finally { foreach($key in $previous.Keys){
 if ($null -eq $previous[$key]) { Remove-Item -LiteralPath "Env:$key" -ErrorAction SilentlyContinue }
 else { [Environment]::SetEnvironmentVariable($key,$previous[$key]) }
} }
