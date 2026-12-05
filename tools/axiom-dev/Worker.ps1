param(
    [ValidateSet('Status', 'Start', 'Restart', 'ClearOld', 'Supervise', 'Ensure')]
    [string]$Action = 'Status',
    [int[]]$WatcherPid = @(),
    [switch]$WaitForIdle
)

$ErrorActionPreference = 'Stop'
$repo = (Resolve-Path (Join-Path $PSScriptRoot '../..')).Path
$state = Join-Path $repo 'target/axiom-dev'
$entry = Join-Path $PSScriptRoot 'server.mjs'
$lease = Join-Path $state 'dev-server.lock'
$hasher = [Security.Cryptography.SHA256]::Create()
try { $scope = [BitConverter]::ToString($hasher.ComputeHash([Text.Encoding]::UTF8.GetBytes($repo.ToLowerInvariant()))).Replace('-', '') }
finally { $hasher.Dispose() }

function Enter-Mutex($mutex, $milliseconds) {
    try { $mutex.WaitOne($milliseconds) } catch [Threading.AbandonedMutexException] { $true }
}

function Get-WorkerSessions {
    foreach ($file in Get-ChildItem -LiteralPath $state -Filter 'engine-session-*.json' -ErrorAction SilentlyContinue) {
        if ($file.Name -notmatch '^engine-session-(\d+)\.json$') { continue }
        $id = [int]$Matches[1]
        try { $session = Get-Content -LiteralPath $file.FullName -Raw | ConvertFrom-Json } catch { continue }
        if ($session.pid -ne $id -or $session.origin -notmatch '^http://127\.0\.0\.1:[1-9]\d*$' -or
            $session.token -notmatch '^[a-f0-9]{48}$') { continue }
        $process = Get-Process -Id $id -ErrorAction SilentlyContinue
        $verified = $process -and $process.ProcessName -eq 'node' -and
            [math]::Abs(($process.StartTime.ToUniversalTime() - ([datetime]$session.started).ToUniversalTime()).TotalSeconds) -lt 90
        [pscustomobject]@{ Id = $id; File = $file.FullName; Origin = $session.origin; Token = $session.token
            Process = $process; Verified = $verified }
    }
}

function Invoke-Worker($session, $route, $method = 'Get') {
    Invoke-RestMethod -Uri ($session.Origin + $route) -Method $method -TimeoutSec 15 -Headers @{'X-Axiom-Session' = $session.Token}
}

if ($Action -eq 'Ensure') {
    $singleton = [Threading.Mutex]::new($false, "AxiomDev-Supervisor-$scope")
    $launchSupervisor = Enter-Mutex $singleton 0
    if ($launchSupervisor) { $singleton.ReleaseMutex() }
    $singleton.Dispose()
    if ($launchSupervisor) {
        $logs = Join-Path $state ('supervisor-' + [guid]::NewGuid().ToString('N'))
        New-Item -ItemType Directory -Path $logs | Out-Null
        $launch = @{FilePath = (Get-Process -Id $PID).Path; WindowStyle = 'Hidden'; WorkingDirectory = $repo
            ArgumentList = '-NoProfile -ExecutionPolicy Bypass -File "' + $PSCommandPath + '" Supervise'
            RedirectStandardOutput = (Join-Path $logs 'supervisor.log'); RedirectStandardError = (Join-Path $logs 'supervisor.err')}
        Start-Process @launch
    }
    & $PSCommandPath Start
    return
}

if ($Action -eq 'Supervise') {
    $singleton = [Threading.Mutex]::new($false, "AxiomDev-Supervisor-$scope")
    if (-not (Enter-Mutex $singleton 0)) { $singleton.Dispose(); return }
    $wait = 5
    try {
        while ($true) {
            try {
                $owner = if (Test-Path -LiteralPath $lease) { Get-Content -LiteralPath $lease -Raw | ConvertFrom-Json }
                $current = Get-WorkerSessions | Where-Object { $_.Verified -and $_.Id -eq $owner.pid }
                if (-not $current) {
                    if (Get-WorkerSessions | Where-Object Verified) { & $PSCommandPath ClearOld }
                    & $PSCommandPath Start
                }
                $wait = 5
            } catch {
                Write-Warning ("Worker restart will retry. " + $_.Exception.Message)
                $wait = [math]::Min(60, $wait * 2)
            }
            Start-Sleep -Seconds $wait
        }
    } finally { $singleton.ReleaseMutex(); $singleton.Dispose() }
}

$lifecycle = $null
if ($Action -in 'Start','Restart') {
    $lifecycle = [Threading.Mutex]::new($false, "AxiomDev-Lifecycle-$scope")
    if (-not (Enter-Mutex $lifecycle 20000)) { $lifecycle.Dispose(); throw 'Another worker start or restart is in progress.' }
}
try {
$sessions = @(Get-WorkerSessions)
$owner = if (Test-Path -LiteralPath $lease) { Get-Content -LiteralPath $lease -Raw | ConvertFrom-Json }
$current = $sessions | Where-Object { $_.Verified -and $_.Id -eq $owner.pid }
if ($Action -eq 'Status') {
    $sessions | Select-Object Id, Origin, @{Name='State'; Expression={
        if ($_.Verified) { if ($_.Id -eq $owner.pid) { 'Current' } else { 'Old' } }
        elseif ($_.Process) { 'Unverified PID' } else { 'Stale session' }
    }}
    return
}

if ($Action -eq 'ClearOld') {
    $processes = Get-CimInstance Win32_Process
    $lanes = @(Get-ChildItem -LiteralPath $state -Filter '*lane.lock' -ErrorAction SilentlyContinue | ForEach-Object {
        (Get-Content -LiteralPath $_.FullName -Raw | ConvertFrom-Json).pid
    })
    foreach ($session in $sessions) {
        if (-not $session.Process -or $session.Process.ProcessName -ne 'node') {
            Remove-Item -LiteralPath $session.File
            continue
        }
        if (-not $session.Verified -or $session.Id -eq $owner.pid -or $session.Id -in $lanes) { continue }
        $record = $processes | Where-Object ProcessId -eq $session.Id
        if (-not (Get-NetTCPConnection -OwningProcess $session.Id -LocalPort ([uri]$session.Origin).Port -State Listen -ErrorAction SilentlyContinue) -or
            ($processes | Where-Object { $_.ParentProcessId -eq $session.Id -and $_.Name -ne 'conhost.exe' })) { continue }
        try { $game = Invoke-Worker $session '/api/game' } catch { Write-Warning "Could not verify old worker $($session.Id)."; continue }
        if ($game.running -or $game.building) { continue }
        $check = Get-CimInstance Win32_Process -Filter "ProcessId=$($session.Id)"
        if ($check.CreationDate -ne $record.CreationDate -or $check.CommandLine -ne $record.CommandLine) { continue }
        Stop-Process -InputObject $session.Process
        if ($session.Process.WaitForExit(10000)) {
            Remove-Item -LiteralPath $session.File -ErrorAction SilentlyContinue
            "Stopped old AXIOM Dev worker $($session.Id)"
        }
    }
    foreach ($id in $WatcherPid) {
        $watcher = $processes | Where-Object ProcessId -eq $id
        if (-not $watcher) { continue }
        if ($watcher.Name -ne 'node.exe' -or $watcher.CommandLine -notmatch 'axiom-dev[\\/]parity-cli\.mjs"?\s+watch(?:\s|$)') {
            Write-Warning "Process $id is not a parity watcher."
            continue
        }
        if ($id -in $lanes -or ($processes | Where-Object { $_.ParentProcessId -eq $id -and $_.Name -ne 'conhost.exe' })) {
            Write-Warning "Parity watcher $id still has active work."
            continue
        }
        $check = Get-CimInstance Win32_Process -Filter "ProcessId=$id"
        if ($check.CreationDate -eq $watcher.CreationDate -and $check.CommandLine -eq $watcher.CommandLine) {
            Stop-Process -Id $id
            "Stopped old parity watcher $id"
        }
    }
    return
}

if ($current -and $Action -eq 'Start') {
    if ((Invoke-Worker $current '/api/worker').pid -ne $current.Id) { throw 'Worker identity could not be verified.' }
    [pscustomobject]@{ Id = $current.Id; Origin = $current.Origin }
    return
}
if ($sessions | Where-Object { $_.Verified -and $_.Id -ne $owner.pid }) {
    throw 'Older workers are still running. Run ClearOld and check Status before starting another worker.'
}
if ($current) {
    while (-not $current.Process.HasExited) {
        try { $activity = Invoke-Worker $current '/api/worker' } catch {
            if (-not $WaitForIdle -or $_.Exception.Response) { throw }
            Start-Sleep -Seconds 1
            continue
        }
        if ($activity.pid -ne $current.Id) { throw 'Worker identity could not be verified.' }
        if (-not ($activity.running -or $activity.building -or $activity.lanes.Count)) {
            try {
                $null = Invoke-Worker $current '/api/worker' 'Post'
                break
            } catch {
                if (-not $WaitForIdle -or [int]$_.Exception.Response.StatusCode -ne 409) { throw }
            }
        } elseif (-not $WaitForIdle) {
            throw 'The worker has active work. Use Restart -WaitForIdle to switch workers when it finishes.'
        }
        Start-Sleep -Milliseconds 350
    }
    if (-not $current.Process.WaitForExit(10000)) { throw 'The worker did not exit within ten seconds.' }
}

$logs = Join-Path $state ('worker-' + [datetime]::UtcNow.ToString('yyyyMMdd-HHmmss'))
New-Item -ItemType Directory -Force -Path $logs | Out-Null
$launch = @{FilePath = (Get-Command node).Source; ArgumentList = '"' + $entry + '"'; WorkingDirectory = $repo
    WindowStyle = 'Hidden'; PassThru = $true; RedirectStandardOutput = (Join-Path $logs 'server.log')
    RedirectStandardError = (Join-Path $logs 'server.err')}
$process = Start-Process @launch
for ($retry = 0; $retry -lt 40; $retry++) {
    if ($process.HasExited) { throw "AXIOM Dev exited during startup. See $logs\server.err." }
    $session = Get-WorkerSessions | Where-Object { $_.Verified -and $_.Id -eq $process.Id }
    $ready = $false
    try { $ready = $session -and (Invoke-Worker $session '/api/worker').pid -eq $process.Id } catch { }
    if ($ready) {
        [pscustomobject]@{ Id = $process.Id; Origin = $session.Origin; Logs = $logs }
        return
    }
    Start-Sleep -Milliseconds 250
}
if (-not $process.HasExited) { Stop-Process -InputObject $process }
throw "AXIOM Dev did not become ready. See $logs\server.err."
} finally {
    if ($lifecycle) { $lifecycle.ReleaseMutex(); $lifecycle.Dispose() }
}
