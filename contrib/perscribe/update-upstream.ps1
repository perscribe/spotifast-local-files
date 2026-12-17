<#
.SYNOPSIS
Carries the local-files mod forward to the newest upstream Spotifast release.

.DESCRIPTION
Fetches the tags of the `upstream` remote (crmne/spotifast) into
refs/upstream-tags, apart from this fork's own vX.Y.Z tags, finds the newest
release that the current branch does not contain yet, creates the
branch update/<tag> from the current branch and merges the tag into it with a
real merge commit, so the mod's history stays intact.

On a conflict it stops, lists the conflicted files and leaves update/<tag>
checked out with the merge in progress for a person to resolve.
On a clean merge it runs cargo fmt, clippy and the test suite and reports each
result. It never pushes, and never moves or rewrites the branch it started
from: that branch stays where it was, and `git switch <branch>` returns to it.

-DryRun changes nothing: it reports the newest release and whether merging it
would conflict, using `git merge-tree --write-tree`.

Exit codes: 0 up to date, dry run done, or merged with every check passing;
1 refused (dirty tree, detached HEAD, branch exists, missing tool);
2 merge conflicts left to resolve; 3 merged but a check failed.

.PARAMETER DryRun
Only report the newest release tag and whether a merge conflicts.

.PARAMETER Remote
The remote that holds the upstream release tags. Default: upstream.

.PARAMETER ToolchainRoot
Optional folder holding `cargo` and `rustup` homes (cargo\bin, rustup) and
optionally w64devkit\bin, for a Rust toolchain that is not on PATH. Defaults
to the SPOTIFAST_TOOLCHAIN environment variable.

.PARAMETER SkipMilkDrop
Runs clippy and the tests with `--no-default-features`, leaving out MilkDrop
and native Soloist audio capture, for a machine without their native
prerequisites (vcpkg, CMake, libclang, the Windows SDK audio headers), such
as the GNU Windows toolchain.

.EXAMPLE
powershell -ExecutionPolicy Bypass -File contrib\perscribe\update-upstream.ps1 -DryRun
#>
[CmdletBinding()]
param(
    [switch]$DryRun,
    [string]$Remote = 'upstream',
    [string]$ToolchainRoot = $env:SPOTIFAST_TOOLCHAIN,
    [switch]$SkipMilkDrop
)

# Native tools report through $LASTEXITCODE. 'Stop' would turn git's progress
# lines on stderr into errors under Windows PowerShell 5.1.
$ErrorActionPreference = 'Continue'

# This fork numbers its own releases vX.Y.Z too, so upstream's tags are kept
# apart: one name may stand for two different releases.
$TagSpace = 'refs/upstream-tags'

function Write-Step([string]$Text) {
    Write-Host "==> $Text"
}

function Stop-Script([int]$Code, [string]$Text) {
    if ($Code -eq 0) {
        Write-Host $Text
    } else {
        Write-Host "update-upstream: $Text" -ForegroundColor Red
    }
    exit $Code
}

function Get-ReleaseTags {
    $tags = @()
    foreach ($name in (git for-each-ref '--format=%(refname:lstrip=2)' $TagSpace)) {
        if ($name -match '^v(\d+)\.(\d+)\.(\d+)$') {
            $tags += [pscustomobject]@{
                Name    = $name
                Version = [version]"$($Matches[1]).$($Matches[2]).$($Matches[3])"
            }
        }
    }
    return @($tags | Sort-Object Version)
}

function Test-Contains([string]$Tag) {
    git merge-base --is-ancestor "$TagSpace/$Tag" HEAD
    return ($LASTEXITCODE -eq 0)
}

$top = git rev-parse --show-toplevel
if ($LASTEXITCODE -ne 0) {
    Stop-Script 1 'run this from inside the Spotifast checkout.'
}
Set-Location -LiteralPath $top

$branch = git symbolic-ref --quiet --short HEAD
$detached = ($LASTEXITCODE -ne 0)
if ($detached) {
    $branch = git rev-parse --short HEAD
    if (-not $DryRun) {
        Stop-Script 1 'HEAD is detached. Check out the mod branch first.'
    }
}

git remote get-url $Remote | Out-Null
if ($LASTEXITCODE -ne 0) {
    Stop-Script 1 "no remote named '$Remote'. Add it with: git remote add $Remote https://github.com/crmne/spotifast.git"
}

Write-Step "Fetching tags from $Remote"
git fetch --no-tags --quiet $Remote "+refs/tags/v*:$TagSpace/v*"
if ($LASTEXITCODE -ne 0) {
    Stop-Script 1 "git fetch from $Remote failed."
}

$releases = Get-ReleaseTags
if ($releases.Count -eq 0) {
    Stop-Script 1 'no vX.Y.Z release tags found.'
}

# The newest release this branch already holds, and the newest it does not.
$current = $null
$newest = $null
foreach ($release in $releases) {
    if (Test-Contains $release.Name) {
        $current = $release
    }
}
foreach ($release in $releases) {
    if ($null -ne $current -and $release.Version -le $current.Version) {
        continue
    }
    if (-not (Test-Contains $release.Name)) {
        $newest = $release
    }
}

if ($null -eq $current) {
    $currentName = 'no release'
} else {
    $currentName = $current.Name
}
Write-Host "Branch $branch contains $currentName."

if ($null -eq $newest) {
    Stop-Script 0 "Up to date at $currentName."
}
$tag = $newest.Name
$tagRef = "$TagSpace/$tag"
Write-Host "Newest upstream release: $tag."

if ($DryRun) {
    # --write-tree touches neither the index nor the working tree; exit 1
    # means conflicts, listed after the tree id until the first blank line.
    $output = @(git merge-tree --write-tree --name-only --no-messages HEAD $tagRef)
    $code = $LASTEXITCODE
    if ($code -eq 0) {
        Stop-Script 0 "Dry run: merging $tag into $branch is clean."
    }
    if ($code -ne 1) {
        Stop-Script 1 "git merge-tree failed with exit code $code."
    }
    Write-Host "Dry run: merging $tag into $branch conflicts in:"
    $files = @()
    foreach ($line in ($output | Select-Object -Skip 1)) {
        if ($line -eq '') {
            break
        }
        $files += $line
    }
    foreach ($file in ($files | Select-Object -Unique)) {
        Write-Host "  $file"
    }
    exit 0
}

$dirty = git status --porcelain --untracked-files=normal
if ($dirty) {
    Stop-Script 1 'the working tree has changes. Commit or set them aside first.'
}

$target = "update/$tag"
git show-ref --verify --quiet "refs/heads/$target"
if ($LASTEXITCODE -eq 0) {
    Stop-Script 1 "branch $target already exists. Delete or rename it to start over."
}

Write-Step "Creating $target from $branch"
git switch --quiet -c $target
if ($LASTEXITCODE -ne 0) {
    Stop-Script 1 "could not create $target."
}

Write-Step "Merging $tag"
git merge --no-ff --no-edit -m "Merge Spotifast $tag into $branch" $tagRef
if ($LASTEXITCODE -ne 0) {
    $conflicts = @(git diff --name-only --diff-filter=U)
    if ($conflicts.Count -eq 0) {
        Stop-Script 1 "git merge failed without conflicts. Inspect $target; 'git merge --abort' undoes it."
    }
    Write-Host ''
    Write-Host "Merging $tag conflicts in:" -ForegroundColor Yellow
    foreach ($file in $conflicts) {
        Write-Host "  $file"
    }
    Write-Host ''
    Write-Host "Branch $target is left checked out with the merge in progress. Resolve the"
    Write-Host "files above, keeping both upstream's change and the mod's behaviour, then"
    Write-Host "'git add' them, 'git commit', and run this script's checks by hand. To give up:"
    Write-Host "  git merge --abort; git switch $branch; git branch -D $target"
    exit 2
}

if ($ToolchainRoot) {
    $env:CARGO_HOME = Join-Path $ToolchainRoot 'cargo'
    $env:RUSTUP_HOME = Join-Path $ToolchainRoot 'rustup'
    $extra = @((Join-Path $env:CARGO_HOME 'bin'), (Join-Path $ToolchainRoot 'w64devkit\bin'))
    $env:Path = ($extra -join ';') + ';' + $env:Path
}
if (-not (Get-Command cargo -ErrorAction SilentlyContinue)) {
    Stop-Script 1 "merged into $target, but cargo is not on PATH. Pass -ToolchainRoot or set SPOTIFAST_TOOLCHAIN, then rerun the checks."
}

$features = @()
if ($SkipMilkDrop) {
    $features = @('--no-default-features')
}
$featureText = ''
if ($features.Count -gt 0) {
    $featureText = ' ' + ($features -join ' ')
}
$checks = @(
    @{ Name = 'cargo fmt --all --check'; Arguments = @('fmt', '--all', '--check') },
    @{ Name = "cargo clippy --locked --all-targets$featureText -- -D warnings"; Arguments = @('clippy', '--locked', '--all-targets') + $features + @('--', '-D', 'warnings') },
    @{ Name = "cargo test --locked --all-targets$featureText"; Arguments = @('test', '--locked', '--all-targets') + $features }
)
$results = @()
foreach ($check in $checks) {
    Write-Step $check.Name
    & cargo @($check.Arguments)
    $results += [pscustomobject]@{ Check = $check.Name; Passed = ($LASTEXITCODE -eq 0) }
}

Write-Host ''
Write-Host "Merged $tag into $target (from $branch). Nothing was pushed."
$failed = $false
foreach ($result in $results) {
    if ($result.Passed) {
        Write-Host "  PASS  $($result.Check)" -ForegroundColor Green
    } else {
        Write-Host "  FAIL  $($result.Check)" -ForegroundColor Red
        $failed = $true
    }
}
if ($failed) {
    Write-Host "Fix the failures on $target and commit them before using it."
    exit 3
}
Write-Host "All checks passed. Review $target, then merge it into $branch when ready."
exit 0
