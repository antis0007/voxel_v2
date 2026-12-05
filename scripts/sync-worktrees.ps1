<#
.SYNOPSIS
Audits voxel_v2_backup worktrees, keeps `main` synced with `integration/shared-tree-20261114`,
and flags any worktree that is behind `main`.
#>
param(
    [string]$MainRepo = "C:/dev/voxel_v2_backup",
    [string]$IntegrationBranch = "integration/shared-tree-20261114"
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

Write-Host "`n=== Worktree Audit ===" -ForegroundColor Cyan
$lines = git -C $MainRepo worktree list --porcelain
$currentPath = $null
foreach ($line in $lines) {
    if ($line -match '^worktree (.+)$') {
        $currentPath = $matches[1]
    } elseif ($line -match '^HEAD ([0-9a-f]+)$' -and $currentPath) {
        $head = $matches[1]
        $behindMain = git -C $MainRepo rev-list --count "$head..main" 2>$null
        $aheadMain = git -C $MainRepo rev-list --count "main..$head" 2>$null
        $wtDirty = git -C $currentPath status --porcelain 2>$null
        $dirtyFlag = if ($wtDirty) { "DIRTY" } else { "clean" }
        if ([int]$behindMain -gt 0) {
            Write-Host "[BEHIND -$behindMain / +$aheadMain | $dirtyFlag] $currentPath" -ForegroundColor Yellow
        } else {
            Write-Host "[UP-TO-DATE +$aheadMain | $dirtyFlag] $currentPath" -ForegroundColor Green
        }
        $currentPath = $null
    }
}
