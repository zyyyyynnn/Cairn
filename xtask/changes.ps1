# SPDX-License-Identifier: Apache-2.0
param([string[]]$Paths)
$ErrorActionPreference = 'Stop'

if (!$PSBoundParameters.ContainsKey('Paths') -and $env:GITHUB_EVENT_NAME -eq 'pull_request') {
    $diff = [Diagnostics.ProcessStartInfo]::new('git', 'diff --name-only --no-renames -z HEAD^1 HEAD --')
    $diff.WorkingDirectory = Split-Path -Parent $PSScriptRoot
    $diff.RedirectStandardOutput = $true
    $git = [Diagnostics.Process]::Start($diff)
    $files = $git.StandardOutput.ReadToEnd()
    $git.WaitForExit()
    if ($git.ExitCode) { throw 'Cannot classify the pull request merge' }
    $Paths = $files.Split([char]0, [StringSplitOptions]::RemoveEmptyEntries)
}

$work = [Collections.Generic.HashSet[string]]::new()
foreach ($path in $Paths) {
    switch -CaseSensitive -Regex ($path) {
        '(^docs/|^\.agents/|^\.codegraph/|^\.github/ISSUE_TEMPLATE/|^skills-lock\.json$|\.md$)' { continue }
        '^\.github/workflows/(cache-gc|forge-warmup|release-coordinator|mutants|ota)\.yml$' { [void]$work.Add('workflow'); continue }
        '^desktop/tests/' { [void]$work.Add('ui'); continue }
        '^crates/(cairn-cli|cairn-content|cairn-ntfs|cairn-service|cairn-worker)/' { [void]$work.Add('engine'); continue }
        default { [void]$work.Add('full') }
    }
}

$full = !$Paths.Count -or $work.Contains('full')
$rust = $full -or $work.Contains('engine')
$ui = $full -or $work.Contains('ui')
$stages = @(
    if ($rust) {
        @{ stage = 'engine-quality'; name = 'Quality / Engine & Tooling'; lineage = 'quality-engine'; save = $true }
        @{ stage = 'desktop-quality'; name = 'Quality / Desktop'; lineage = 'quality-desktop'; save = $true }
    } elseif ($work.Contains('workflow')) {
        @{ stage = 'automation'; name = 'Repository & Workflow Checks'; lineage = 'dev-engine'; save = $false }
    } elseif ($ui) {
        @{ stage = 'repository'; name = 'Repository Gates'; lineage = 'dev-engine'; save = $false }
    } else {
        @{ stage = 'docs'; name = 'Documentation Gates'; lineage = 'dev-engine'; save = $false }
    }
)

$inventory = $env:GITHUB_EVENT_NAME -eq 'pull_request'
$tests = @(
    if ($rust) {
        @{ stage = 'engine'; name = 'Engine & Tooling'; lineage = 'dev-engine'; save = $true; inventory = $inventory }
        @{ stage = 'desktop'; name = 'Desktop & Setup'; lineage = 'dev-desktop'; save = $true; inventory = $inventory }
    }
)

$desktop = @(
    if ($ui) {
        @{ stage = 'headless'; name = 'Desktop UI / Headless'; lineage = 'dev-ui'; save = $true }
        @{ stage = 'windows'; name = 'Desktop UI / Win32'; lineage = 'dev-ui'; save = $false }
        if (!$rust) { @{ stage = 'bindings'; name = 'Desktop Bindings'; lineage = 'dev-bytecode'; save = $false } }
    }
)
"rust=$($rust.ToString().ToLowerInvariant())"
"verify=$(ConvertTo-Json -InputObject $stages -Compress)"
"tests=$(ConvertTo-Json -InputObject $tests -Compress)"
"desktop=$(ConvertTo-Json -InputObject $desktop -Compress)"
