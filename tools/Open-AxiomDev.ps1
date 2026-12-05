param([switch]$NoBrowser, [switch]$AppWindow)
$ErrorActionPreference = 'Stop'
$repo = (Resolve-Path (Join-Path $PSScriptRoot '..')).Path
$lockName = 'AxiomDev-Open-' + ([Convert]::ToBase64String([Text.Encoding]::UTF8.GetBytes($repo)).Replace('\','_').Replace('/','_'))
$openLock = [Threading.Mutex]::new($false, $lockName)
$held = $false
try {
    try { $held = $openLock.WaitOne(30000) } catch [Threading.AbandonedMutexException] { $held = $true }
    if (-not $held) { throw 'AXIOM Dev is already opening. Please wait a moment.' }
    if (-not (Get-Command node -ErrorAction SilentlyContinue)) { throw 'AXIOM Dev needs Node.js 22 or newer.' }
    if (-not $env:AXIOM_CODEX_PATH) {
        $codex = Get-Command codex.exe -CommandType Application -ErrorAction SilentlyContinue | Select-Object -First 1
        if ($codex) { $env:AXIOM_CODEX_PATH = $codex.Source }
        else {
            foreach ($package in (Get-AppxPackage -Name OpenAI.Codex -ErrorAction SilentlyContinue)) {
                $candidate = Join-Path $package.InstallLocation 'app\resources\codex.exe'
                if (Test-Path -LiteralPath $candidate) { $env:AXIOM_CODEX_PATH = $candidate; break }
            }
        }
    }
    # UI opening reuses the current worker without waiting for Restart -WaitForIdle.
    $session = $null
    try {
        $state = Join-Path $repo 'target/axiom-dev'
        $owner = Get-Content -LiteralPath (Join-Path $state 'dev-server.lock') -Raw | ConvertFrom-Json
        if ([string]$owner.pid -notmatch '^[1-9]\d*$') { throw 'Invalid worker owner.' }
        $candidate = Get-Content -LiteralPath (Join-Path $state ('engine-session-' + $owner.pid + '.json')) -Raw | ConvertFrom-Json
        if ($candidate.pid -ne $owner.pid -or $candidate.origin -notmatch '^http://127\.0\.0\.1:[1-9]\d*$' -or
            $candidate.token -notmatch '^[a-f0-9]{48}$') { throw 'Invalid worker session.' }
        $process = Get-Process -Id $candidate.pid -ErrorAction Stop
        if ($process.ProcessName -ne 'node' -or
            [math]::Abs(($process.StartTime.ToUniversalTime() - ([datetime]$candidate.started).ToUniversalTime()).TotalSeconds) -ge 90) {
            throw 'Worker process identity changed.'
        }
        $activity = Invoke-RestMethod -Uri ($candidate.origin + '/api/worker') -TimeoutSec 5 -Headers @{'X-Axiom-Session' = $candidate.token}
        $ownerNow = Get-Content -LiteralPath (Join-Path $state 'dev-server.lock') -Raw | ConvertFrom-Json
        if ($activity.pid -eq $candidate.pid -and $ownerNow.id -eq $owner.id -and $ownerNow.pid -eq $owner.pid) { $session = $candidate }
    } catch { $session = $null }
    if (-not $session) {
        $worker = & (Join-Path $PSScriptRoot 'axiom-dev/Worker.ps1') Ensure
        $session = Get-Content -LiteralPath (Join-Path $repo ('target/axiom-dev/engine-session-' + $worker.Id + '.json')) -Raw | ConvertFrom-Json
    }
    $url = $session.origin + '/#' + $session.token
    if ($NoBrowser) { Write-Output $url; return }
    $profile = Join-Path $repo 'target/axiom-dev/app-browser'
    $browser = @("${env:ProgramFiles(x86)}\Microsoft\Edge\Application\msedge.exe", "$env:ProgramFiles\Microsoft\Edge\Application\msedge.exe", "$env:ProgramFiles\Google\Chrome\Application\chrome.exe") |
        Where-Object { Test-Path -LiteralPath $_ } | Select-Object -First 1
    if (-not $browser) { Start-Process $url; return }
    # A dedicated browser profile owns one app window, separate from personal browsing.
    $existing = Get-CimInstance Win32_Process -Filter "name = 'msedge.exe' OR name = 'chrome.exe'" |
        Where-Object { $_.CommandLine -and $_.CommandLine.Contains($profile) -and $_.CommandLine.Contains('--app=') }
    foreach ($record in $existing) {
        $process = Get-Process -Id $record.ProcessId -ErrorAction SilentlyContinue
        if ($process -and $process.MainWindowHandle -ne [IntPtr]::Zero -and $record.CommandLine.Contains($url)) {
            Add-Type -TypeDefinition @"
using System;
using System.Runtime.InteropServices;
public static class AxiomDevWindow {
 [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr window);
 [DllImport("user32.dll")] public static extern bool ShowWindowAsync(IntPtr window, int command);
}
"@
            [void][AxiomDevWindow]::ShowWindowAsync($process.MainWindowHandle, 9)
            [void][AxiomDevWindow]::SetForegroundWindow($process.MainWindowHandle)
            return
        }
    }
    Start-Process -FilePath $browser -ArgumentList ('--app="{0}" --user-data-dir="{1}" --no-first-run --no-default-browser-check' -f $url, $profile)
    # Keep launch serialization until the new app window can be discovered by another click.
    for ($attempt = 0; $attempt -lt 30; $attempt++) {
        $opened = Get-CimInstance Win32_Process -Filter "name = 'msedge.exe' OR name = 'chrome.exe'" |
            Where-Object { $_.CommandLine -and $_.CommandLine.Contains($profile) -and $_.CommandLine.Contains('--app=') } |
            ForEach-Object { Get-Process -Id $_.ProcessId -ErrorAction SilentlyContinue } |
            Where-Object { $_.MainWindowHandle -ne [IntPtr]::Zero }
        if ($opened) { break }
        Start-Sleep -Milliseconds 200
    }
} catch {
    if ($AppWindow) {
        Add-Type -AssemblyName System.Windows.Forms
        [void][Windows.Forms.MessageBox]::Show($_.Exception.Message + "`n`nOpen the AXIOM Dev shortcut again to retry.", 'AXIOM Dev', 'OK', 'Error')
    } else { Write-Error $_ }
    exit 1
} finally {
    if ($held) { $openLock.ReleaseMutex() }
    $openLock.Dispose()
}
