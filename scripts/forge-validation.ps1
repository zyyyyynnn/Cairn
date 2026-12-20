# SPDX-License-Identifier: Apache-2.0
param(
    [ValidateSet('All','Engine','Service','Tooling','Desktop','Wrapper','Release')]
    [string]$Stage = 'All',
    [ValidateSet('Both','Cargo','Forge')]
    [string]$Inventory = 'Both'
)
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
$xtask = Join-Path $PSScriptRoot 'xtask.ps1'
$reports = if ($env:GITHUB_ACTIONS -eq 'true') { $env:RUNNER_TEMP } else { Join-Path $root 'target/forge-validation' }
New-Item -ItemType Directory -Force -Path $reports | Out-Null
function Get-CairnSelection([string]$Group) {
    $selection = & $xtask test-groups $Group
    if ($LASTEXITCODE -or !$selection) { throw "Missing test plan for $Group" }
    $selection
}
function Compare-CairnInventory([string]$Label) {
    $group = $Label.ToLowerInvariant()
    $options = @(Get-CairnSelection $group)
    $packages = for ($i=0; $i -lt $options.Count; $i++) {
        if ($options[$i] -eq '-p') { $options[$i+1] }
    }
    if ($Inventory -ne 'Forge') {
        $target = $env:CARGO_TARGET_DIR
        try {
            $env:CARGO_TARGET_DIR = Join-Path $root 'target/nextest'
            $json = & cargo nextest list --release --locked @options --message-format json
            if ($LASTEXITCODE) { throw "Cannot list nextest tests for $Label" }
            $suites = ($json -join "`n" | ConvertFrom-Json -AsHashtable)['rust-suites']
            $expected = @(foreach ($suite in $suites.Values) {
                foreach ($name in $suite.testcases.Keys) { "$($suite['binary-id']) $name" }
            })
            if (!$expected.Count) { throw "Empty nextest inventory for $Label" }
            $expected | Sort-Object -CaseSensitive | Set-Content (Join-Path $reports "$Label.Cargo.tests")
        } finally { $env:CARGO_TARGET_DIR = $target }
    }
    if ($Inventory -eq 'Cargo') { return }
    $lines = & $xtask inventory $group
    if ($LASTEXITCODE) { throw "Forge test inventory failed for $Label" }
    $prefix = ($packages | ForEach-Object { [regex]::Escape($_) }) -join '|'
    $actual = @($lines | Where-Object { $_ -cmatch "^(?:$prefix)(?:::\S+)?\s+" })
    if (!$actual.Count) { throw "Empty Forge inventory for $Label" }
    $actual | Sort-Object -CaseSensitive | Set-Content (Join-Path $reports "$Label.Forge.tests")
    if ($Inventory -eq 'Both') {
        $delta = Compare-Object $expected $actual -CaseSensitive
        if ($delta) { throw "Test inventories differ for $Label. $($delta | Out-String)" }
        Write-Host "$Label matched $($actual.Count) tests"
    }
}
Push-Location $root
try {
    if ($Stage -eq 'Wrapper') {
        & $xtask forge diagnose
        if ($LASTEXITCODE) { throw 'Forge diagnostics failed' }
        & $xtask forge test -p cairn-core
        if ($LASTEXITCODE) { throw 'Forge test failed' }
        $output = & $xtask forge build -p cairn-forge-missing-package 2>&1 | Out-String
        if (!$LASTEXITCODE -or $output -notmatch 'cairn-forge-missing-package') { throw "Expected a missing-package failure. $output" }
        exit 0
    }
    if ($Stage -eq 'Release') {
        & $xtask ci-release --build-only
        exit $LASTEXITCODE
    }
    $groups = if ($Stage -eq 'All') { & $xtask test-groups } else { $Stage }
    if (!$groups) { throw 'Empty group list' }
    foreach ($group in $groups) { Compare-CairnInventory $group }
} finally { Pop-Location }
exit 0
