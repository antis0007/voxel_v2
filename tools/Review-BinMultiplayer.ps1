param(
    [string]$Executable = "$PSScriptRoot/../target/debug/deps/minecraft_style_voxel_prototype-bin-review-net.exe",
    [string]$Relay = "$PSScriptRoot/../target/debug/voxel-lobby.exe",
    [string]$Root = "$PSScriptRoot/../target/bin-network-review-$(Get-Date -Format yyyyMMdd-HHmmss)",
    [ValidateRange(1024, 65535)][int]$Port = 27183
)

$ErrorActionPreference = 'Stop'
$repo = Split-Path -Parent $PSScriptRoot
$source = (Resolve-Path -LiteralPath $Executable).Path
$relayExe = (Resolve-Path -LiteralPath $Relay).Path
if (Test-Path -LiteralPath $Root) { throw 'Choose a fresh review directory.' }
$Root = (New-Item -ItemType Directory -Path $Root).FullName
$exe = Join-Path $Root 'candidate.exe'
Copy-Item -LiteralPath $source -Destination $exe
$hash = (Get-FileHash -LiteralPath $exe).Hash
$relayHash = (Get-FileHash -LiteralPath $relayExe).Hash
$address = "127.0.0.1:$Port"
$common = @('--multiplayer-headless', '--multiplayer-trace', '--multiplayer-review-bases',
    '--multiplayer-review-bin', '--multiplayer-run-seconds=240', "--multiplayer-lobby=$address")
$children = [Collections.Generic.List[object]]::new()
$observations = [Collections.Generic.List[object]]::new()
$inventoryObservations = [Collections.Generic.List[object]]::new()

function Start-ReviewProcess($Name, $Path, $Arguments) {
    $info = [Diagnostics.ProcessStartInfo]::new($Path)
    $info.WorkingDirectory = $repo
    $info.UseShellExecute = $false
    $info.CreateNoWindow = $true
    $info.RedirectStandardInput = $true
    $info.RedirectStandardOutput = $true
    $info.RedirectStandardError = $true
    $info.Environment['VOXEL_SAVE_DIR'] = Join-Path $Root "$Name-profile"
    $info.Environment.Remove('VOXEL_RELAY_PASSWORD') | Out-Null
    foreach ($arg in $Arguments) { $info.ArgumentList.Add($arg) }
    $process = [Diagnostics.Process]::Start($info)
    $streams = @(
        foreach ($pair in @(@('stdout', $process.StandardOutput), @('stderr', $process.StandardError))) {
            $path = Join-Path $Root "$Name-$($pair[0]).log"
            $file = [IO.FileStream]::new($path, [IO.FileMode]::Create, [IO.FileAccess]::Write, [IO.FileShare]::ReadWrite, 1, $true)
            [pscustomobject]@{ File = $file; Task = $pair[1].BaseStream.CopyToAsync($file) }
        }
    )
    $child = [pscustomobject]@{ Name = $Name; Process = $process; Streams = $streams; Log = Join-Path $Root "$Name-stderr.log" }
    $children.Add($child)
    $child
}

function Send($Process, $Text) {
    $Process.Process.StandardInput.WriteLine($Text)
    $Process.Process.StandardInput.Flush()
}

function Wait-For($Description, [scriptblock]$Observed, [int]$Seconds = 45) {
    $deadline = [DateTime]::UtcNow.AddSeconds($Seconds)
    do {
        $result = & $Observed
        if ($result) { return $result }
        foreach ($child in $children) {
            if ($child.Process.HasExited) {
                $tail = Get-Content -LiteralPath $child.Log -Tail 5
                throw "$($child.Name) exited during $Description. $tail"
            }
        }
        Start-Sleep -Milliseconds 100
    } while ([DateTime]::UtcNow -lt $deadline)
    throw "Timed out waiting for $Description. See $Root."
}

function Ledger($Peer) {
    $line = Select-String -LiteralPath $Peer.Log -Pattern '^\[bin-network\] ledger=(.+\})$' | Select-Object -Last 1
    if ($line) {
        # The child can still be appending the final line while we poll.
        try { $line.Matches[0].Groups[1].Value | ConvertFrom-Json -ErrorAction Stop }
        catch { return }
    }
}

$tiers = @('Basic Bin', 'Advanced Bin', 'Elite Bin', 'Ultimate Bin')
$capacities = @(4096, 8192, 32768, 262144)
function Wait-Stage($Step, [int]$Tier, [switch]$Withdrawn) {
    $state = Wait-For $Step {
        $hostState = Ledger $hostGame
        $guestState = Ledger $guest
        if (!$hostState -or !$guestState) { return }
        $moved = if ($Withdrawn) { 256 } else { 0 }
        foreach ($peer in @($hostState, $guestState)) {
            if ($peer.tier -ne $Tier -or $peer.name -ne $tiers[$Tier] -or $peer.capacity -ne $capacities[$Tier] -or
                !$peer.autoEject -or $peer.stock -ne (620 - $moved)) { return }
        }
        if ($hostState.cursor -ne 0 -or $guestState.cursor -ne $moved) { return }
        [pscustomobject]@{step = $Step; host = $hostState; guest = $guestState}
    }
    $observations.Add($state)
    $state | ConvertTo-Json -Depth 4 -Compress
}

function Wait-Inventory($Step, [int]$Slots, [int]$Coal, [int]$Torches) {
    $state = Wait-For $Step {
        $hostState = (Ledger $hostGame).guestInventory
        $guestState = (Ledger $guest).inventory
        foreach ($peer in @($hostState, $guestState)) {
            if (!$peer -or $peer.packSlots -ne $Slots -or $peer.coal -ne $Coal -or
                $peer.torches -ne $Torches) { return }
        }
        [pscustomobject]@{step = $Step; hostAuthority = $hostState; guest = $guestState}
    }
    $inventoryObservations.Add($state)
    $state | ConvertTo-Json -Depth 4 -Compress
}

$passed = $false
$failure = $null
try {
    $relayPeer = Start-ReviewProcess 'relay' $relayExe @('--bind', $address)
    $hostGame = Start-ReviewProcess 'host' $exe ($common + @('--multiplayer-online=BinReview',
        '--multiplayer-unlisted', '--multiplayer-ephemeral', '--multiplayer-voxel-mm=1000',
        '--multiplayer-generator=37', '--multiplayer-seed=617'))
    $code = Wait-For 'local lobby registration' {
        $line = Select-String -LiteralPath $hostGame.Log -Pattern 'listed code=([A-Z0-9-]+)' | Select-Object -Last 1
        if ($line) { $line.Matches[0].Groups[1].Value }
    } 90
    $guest = Start-ReviewProcess 'guest' $exe ($common + @("--multiplayer-join-code=$code", '--multiplayer-name=BinGuest'))
    Wait-Stage 'initial' 0
    Send $hostGame 'tp BinGuest 1.5 192.1 3.5'
    Wait-For 'guest within range of bin' {
        Select-String -LiteralPath $guest.Log -Pattern 'ready=true .* at=Vec3\(1\.5,'
    } | Out-Null
    for ($tier = 1; $tier -le 3; $tier++) {
        Send $hostGame 'review-bin-upgrade'
        Wait-Stage $tiers[$tier] $tier
    }
    Send $guest 'review-bin-slot'
    Wait-Stage 'guest-withdrew' 3 -Withdrawn
    Send $guest 'review-bin-slot'
    Wait-Stage 'guest-redeposited' 3
    $before = $observations[$observations.Count - 1].guest.inventory
    Send $hostGame 'review-bin-inventory-seed'
    Wait-Inventory 'guest-inventory-seeded' 27 ($before.coal + 2) $before.torches
    Send $guest 'review-bin-pack-augment'
    Wait-Inventory 'guest-pack-augmented' 36 ($before.coal + 2) $before.torches
    Send $guest 'review-bin-craft-one'
    Wait-Inventory 'guest-crafted-one-batch' 36 ($before.coal + 1) ($before.torches + 4)
    if ($hash -ne (Get-FileHash -LiteralPath $exe).Hash -or $relayHash -ne (Get-FileHash -LiteralPath $relayExe).Hash) {
        throw 'An executable changed during the replay.'
    }
    $passed = $true
} catch {
    $failure = $_.Exception.Message
    throw
} finally {
    foreach ($child in $children) {
        if ($child.Name -ne 'relay' -and !$child.Process.HasExited) {
            try { Send $child 'quit' } catch { Write-Warning $_ }
        }
    }
    for ($at = $children.Count - 1; $at -ge 0; $at--) {
        $child = $children[$at]
        if (!$child.Process.HasExited -and ($child.Name -eq 'relay' -or !$child.Process.WaitForExit(5000))) {
            $child.Process.Kill()
            $child.Process.WaitForExit()
        }
        foreach ($stream in $child.Streams) {
            [void]$stream.Task.GetAwaiter().GetResult()
            $stream.File.Dispose()
        }
    }
    [ordered]@{
        parityId = 'A13-13'; passed = $passed; failure = $failure
        checkedAt = [DateTimeOffset]::UtcNow.ToString('o')
        transport = "Loopback TCP relay on $address"
        executableSha256 = $hash; relaySha256 = $relayHash
        observations = $observations.ToArray()
        inventoryObservations = $inventoryObservations.ToArray()
        scope = 'Headless host and guest on loopback TCP. Paid upgrades, Auto-Eject setting and stock synchronization.'
    } | ConvertTo-Json -Depth 6 | Set-Content -LiteralPath (Join-Path $Root 'receipt.json')
}
"Evidence: $Root"
