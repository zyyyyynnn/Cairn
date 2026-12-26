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
        @{ stage = 'engine-quality'; name = 'Quality / Engine & Tooling'; lineage = 'quality-engine'; save = $true; max_size = '1000M' }
        @{ stage = 'desktop-quality'; name = 'Quality / Desktop'; lineage = 'quality-desktop'; save = $true; max_size = '1500M' }
    } elseif ($work.Contains('workflow')) {
        @{ stage = 'automation'; name = 'Repository & Workflow Checks'; lineage = 'dev-engine'; save = $false; max_size = '1500M' }
    } elseif ($ui) {
        @{ stage = 'repository'; name = 'Repository Gates'; lineage = 'dev-engine'; save = $false; max_size = '1500M' }
    } else {
        @{ stage = 'docs'; name = 'Documentation Gates'; lineage = 'dev-engine'; save = $false; max_size = '1500M' }
    }
)

$tests = @(
    if ($rust) {
        @{ stage = 'engine'; name = 'Engine & Tooling'; lineage = 'dev-engine'; save = $true; max_size = '1500M' }
        @{ stage = 'desktop'; name = 'Desktop & Setup'; lineage = 'dev-desktop'; save = $true; max_size = '1800M' }
    }
)

$desktop = @(
    if ($ui) {
        @{ stage = 'ui'; name = 'Desktop UI / Headless & Win32'; lineage = 'dev-ui'; save = $true; max_size = '3000M' }
        if (!$rust) { @{ stage = 'bindings'; name = 'Desktop Bindings'; lineage = 'dev-bytecode'; save = $false; max_size = '2500M' } }
    }
)
"rust=$($rust.ToString().ToLowerInvariant())"
"verify=$(ConvertTo-Json -InputObject $stages -Compress)"
"tests=$(ConvertTo-Json -InputObject $tests -Compress)"
"desktop=$(ConvertTo-Json -InputObject $desktop -Compress)"
