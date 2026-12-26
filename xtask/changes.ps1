# SPDX-License-Identifier: Apache-2.0
param([string[]]$Paths, [string]$Warmup, [switch]$HeadlessReady)
$ErrorActionPreference = 'Stop'

$workloads = @{
    'engine-tests' = @{ stage = 'engine'; name = 'Engine & Tooling'; lineage = 'dev-engine' }
    'desktop-tests' = @{ stage = 'desktop'; name = 'Desktop & Setup'; lineage = 'dev-desktop' }
    'quality-engine' = @{ stage = 'engine-quality'; name = 'Quality / Engine & Tooling'; lineage = 'quality-engine' }
    'quality-desktop' = @{ stage = 'desktop-quality'; name = 'Quality / Desktop'; lineage = 'quality-desktop' }
    'nsh-headless' = @{ stage = 'headless'; name = 'Desktop UI / Headless'; lineage = 'dev-ui-headless'; host = 'test' }
    'nsh-windows' = @{ stage = 'windows'; name = 'Desktop UI / Win32'; lineage = 'dev-ui-windows'; host = 'windows-host' }
    'nsh-bindings' = @{ stage = 'bindings'; name = 'Desktop Bindings'; lineage = 'dev-bytecode' }
    'nsh-bytecode' = @{ lineage = 'dev-bytecode' }
    'release-engine' = @{ lineage = 'release-engine' }
    'release-desktop' = @{ lineage = 'release-desktop' }
}

if ($Warmup) {
    $task = $workloads[$Warmup]
    if (!$task) { throw "Unknown workload $Warmup" }
    "lineage=$($task.lineage)"
    "install_nsh=$(($Warmup -notin 'engine-tests','quality-engine','release-engine').ToString().ToLowerInvariant())"
    return
}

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
        $workloads['quality-engine'] + @{ publish = 'always' }
        $workloads['quality-desktop'] + @{ publish = 'always' }
    } elseif ($work.Contains('workflow')) {
        @{ stage = 'automation'; name = 'Repository & Workflow Checks'; lineage = 'dev-engine' }
    } elseif ($ui) {
        @{ stage = 'repository'; name = 'Repository Gates'; lineage = 'dev-engine' }
    } else {
        @{ stage = 'docs'; name = 'Documentation Gates'; lineage = 'dev-engine' }
    }
)

$inventory = $env:GITHUB_EVENT_NAME -eq 'pull_request'
$tests = @(
    if ($rust) {
        $workloads['engine-tests'] + @{ inventory = $inventory; publish = 'always' }
        $workloads['desktop-tests'] + @{ inventory = $inventory; publish = 'always' }
    }
)

function Get-NativeInputKey {
    $root = Split-Path -Parent $PSScriptRoot
    $hash = [Security.Cryptography.IncrementalHash]::CreateHash('SHA256')
    function Add-NativeInput([string]$path) {
        if ([IO.File]::GetAttributes($path) -band [IO.FileAttributes]::ReparsePoint) { throw "Unexpected native input link: $path" }
        if ([IO.Directory]::Exists($path)) {
            $entries = [IO.Directory]::GetFileSystemEntries($path)
            # Match hashFiles on the Windows runners that publish these hosts.
            [array]::Sort($entries, [StringComparer]::OrdinalIgnoreCase)
            foreach ($entry in $entries) { Add-NativeInput $entry }
        } else {
            $hash.AppendData([Security.Cryptography.SHA256]::HashData([IO.File]::ReadAllBytes($path)))
        }
    }
    try {
        foreach ($item in 'rust-toolchain.toml','forge-toolchain.toml','.cargo/config.toml','desktop/.cargo/config.toml',
                'Cargo.toml','Cargo.lock','xtask/nsh.lock','xtask/src/nsh_hosts.rs','crates','desktop/ext','desktop/nsh.json') {
            Add-NativeInput (Join-Path $root $item)
        }
        [Convert]::ToHexString($hash.GetHashAndReset()).ToLowerInvariant()
    } finally {
        $hash.Dispose()
    }
}

if ($ui -and $env:GITHUB_ACTIONS -and !$PSBoundParameters.ContainsKey('Paths')) {
    $native = Get-NativeInputKey
    "native=$native"
    $key = "nsh-host-headless-$native"
    $uri = "$env:GITHUB_API_URL/repos/$env:GITHUB_REPOSITORY/actions/caches?key=$key&per_page=100"
    $cache = Invoke-RestMethod $uri -Headers @{ Authorization = "Bearer $env:GH_TOKEN" }
    $HeadlessReady = $cache.actions_caches.Where({
        $_.key -ceq $key -and $_.ref -cin 'refs/heads/main', $env:GITHUB_REF
    }, 'First').Count -gt 0
}

$desktop = @(
    if ($ui) {
        $headless = $workloads['nsh-headless']
        if ($HeadlessReady) {
            foreach ($part in 1, 2) {
                $headless + @{
                    shard = "$part/2"
                    publish = if ($part -eq 1) { 'always' } else { 'never' }
                }
            }
        } else {
            $headless + @{ publish = 'always' }
        }
        $workloads['nsh-windows'] + @{ publish = 'rebuilt' }
        if (!$rust) { $workloads['nsh-bindings'] }
    }
)
"rust=$($rust.ToString().ToLowerInvariant())"
"verify=$(ConvertTo-Json -InputObject $stages -Compress)"
"tests=$(ConvertTo-Json -InputObject $tests -Compress)"
"desktop=$(ConvertTo-Json -InputObject $desktop -Compress)"
