<#
.SYNOPSIS
Audits voxel_v2_backup worktrees, keeps `main` synced with `integration/shared-tree-20261114`,
and flags any worktree that is behind `main`.
#>
param(
    [string]$MainRepo = "C:/dev/voxel_v2_backup",
    [string]$IntegrationBranch = "integration/shared-tree-20261114",
    [switch]$SyncCleanAntigravity
)

$ErrorActionPreference = "Stop"

Write-Host "=== Canonical Repo: $MainRepo ===" -ForegroundColor Cyan
$dirty = git -C $MainRepo status --porcelain
if ($dirty) {
    $count = ($dirty | Measure-Object).Count
    Write-Warning "$MainRepo has $count uncommitted changes. Commit or stash before syncing branches."
} else {
    Write-Host "Working tree clean." -ForegroundColor Green
}

# Fast-forward main to integration branch if main is a strict ancestor
git -C $MainRepo merge-base --is-ancestor main $IntegrationBranch 2>$null
if ($LASTEXITCODE -eq 0) {
    $behind = git -C $MainRepo rev-list --count "main..$IntegrationBranch"
    if ([int]$behind -gt 0) {
        git -C $MainRepo branch -f main $IntegrationBranch
        Write-Host "Fast-forwarded 'main' by $behind commits to match '$IntegrationBranch'." -ForegroundColor Green
    } else {
        Write-Host "'main' is already up to date with '$IntegrationBranch'." -ForegroundColor Green
    }
} else {
    Write-Warning "'main' has diverged from '$IntegrationBranch'; manual merge/rebase needed."
}

# Check remote origin drift so tools branching from origin/HEAD stay current
$originMainBehind = git -C $MainRepo rev-list --count "origin/main..main" 2>$null
if ($LASTEXITCODE -eq 0 -and [int]$originMainBehind -gt 0) {
    Write-Warning "'origin/main' is $originMainBehind commits behind local 'main'. Run: git -C $MainRepo push origin main $IntegrationBranch"
}

Write-Host "`n=== Worktree Audit ===" -ForegroundColor Cyan
$lines = git -C $MainRepo worktree list --porcelain
$currentPath = $null
foreach ($line in $lines) {
    if ($line -match '^worktree (.+)$') {
        $currentPath = $matches[1]
    } elseif ($line -match '^HEAD ([0-9a-f]+)$' -and $currentPath) {
        $head = $matches[1]
        $behindMain = [int](git -C $MainRepo rev-list --count "$head..main" 2>$null)
        $aheadMain = [int](git -C $MainRepo rev-list --count "main..$head" 2>$null)
        $wtDirty = git -C $currentPath status --porcelain 2>$null
        $dirtyFlag = if ($wtDirty) { "DIRTY" } else { "clean" }
        if ($SyncCleanAntigravity -and $behindMain -gt 0 -and $aheadMain -eq 0 -and -not $wtDirty -and $currentPath -match 'antigravity/worktrees/voxel_v2_backup/') {
            git -C $currentPath merge --ff-only main 2>$null
            if ($LASTEXITCODE -eq 0) {
                $behindMain = 0
                Write-Host "[SYNCED +0 | clean] $currentPath" -ForegroundColor Cyan
                $currentPath = $null
                continue
            }
        }
        if ($behindMain -gt 0) {
            Write-Host "[BEHIND -$behindMain / +$aheadMain | $dirtyFlag] $currentPath" -ForegroundColor Yellow
        } else {
            Write-Host "[UP-TO-DATE +$aheadMain | $dirtyFlag] $currentPath" -ForegroundColor Green
        }
        $currentPath = $null
    }
}
