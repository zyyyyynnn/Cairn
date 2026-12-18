# SPDX-License-Identifier: Apache-2.0
$ErrorActionPreference = 'Stop'
if (-not $env:FORGE_HOME) {
    throw 'Set $env:FORGE_HOME = ./scripts/install-forge.ps1 first.'
}

function Measure-ForgeStep([string]$Label, [scriptblock]$Action) {
    $watch = [Diagnostics.Stopwatch]::StartNew()
    & $Action
    if ($LASTEXITCODE) { throw "$Label failed with exit code $LASTEXITCODE" }
    Write-Host ("{0}: {1:N2}s" -f $Label, $watch.Elapsed.TotalSeconds)
}

function ConvertFrom-NextestInventory([string[]]$Lines) {
    $inventory = ($Lines -join [Environment]::NewLine) | ConvertFrom-Json -AsHashtable
    @(foreach ($suite in $inventory['rust-suites'].Values) {
        foreach ($name in $suite.testcases.Keys) { "$($suite['binary-id']) $name" }
    })
}

function Select-ForgeTestLines([string[]]$Lines, [string[]]$Packages) {
    $prefix = ($Packages | ForEach-Object { [regex]::Escape($_) }) -join '|'
    @($Lines | Where-Object { $_ -cmatch "^(?:$prefix)(?:::\S+)?\s+" })
}

function Assert-TestInventory([string]$Label, [string[]]$Expected, [string[]]$Actual) {
    if (!$Expected.Count) { throw "Empty nextest inventory for $Label" }
    $delta = Compare-Object ($Expected | Sort-Object -CaseSensitive) $Actual -CaseSensitive
    if ($delta) { throw "Test inventories differ for ${Label}: $($delta | Out-String)" }
    Write-Host "Test inventories match for ${Label}: $($Expected.Count) tests"
}

function Compare-TestInventory {
    param(
        [Parameter(Mandatory = $true)][string]$Label,
        [Parameter(Mandatory = $true)][string[]]$Packages,
        [string[]]$Features = @(),
        [switch]$UseWrapper
    )
    $packageArgs = @()
    foreach ($package in $Packages) {
        $packageArgs += @('-p', $package)
    }
    $featureArgs = @()
    if ($Features.Count -gt 0) {
        $featureArgs = @('--features', ($Features -join ','))
    }

    $env:CARGO_TARGET_DIR = $script:cargoTarget
    $inventoryJson = & cargo nextest list @packageArgs @featureArgs --message-format json
    if ($LASTEXITCODE) { throw "Cannot list nextest tests for $Label" }
    $expected = @(ConvertFrom-NextestInventory -Lines $inventoryJson)

    if ($UseWrapper) {
        $lines = & $script:xtask forge test --list @packageArgs @featureArgs
    } else {
        $env:CARGO_TARGET_DIR = $script:forgeTarget
        $lines = & $script:forge test --fast --no-llvm-fallback --include-ignored --list @packageArgs @featureArgs
    }
    if ($LASTEXITCODE) { throw "Cannot list Forge tests for $Label" }
    $actual = @(Select-ForgeTestLines -Lines $lines -Packages $Packages)
    Assert-TestInventory -Label $Label -Expected $expected -Actual $actual
}

$repo = Split-Path -Parent $PSScriptRoot
$previousTarget = $env:CARGO_TARGET_DIR
$previousStore = $env:FORGE_STORE
$previousExperimental = $env:FORGE_EXPERIMENTAL_WINDOWS
Push-Location -LiteralPath $repo
try {
    cargo build --locked -p xtask --target-dir (Join-Path $repo 'target')
    if ($LASTEXITCODE) { throw 'Cannot build xtask' }
    $xtask = Join-Path $repo 'target/debug/CairnXtask.exe'
    $script:xtask = $xtask
    $forgeHome = if ([System.IO.Path]::IsPathRooted($env:FORGE_HOME)) {
        $env:FORGE_HOME
    } else {
        Join-Path $repo $env:FORGE_HOME
    }
    $script:forge = Join-Path $forgeHome 'bin/forge.exe'
    if (-not (Test-Path -LiteralPath $script:forge)) {
        throw "Forge executable not found at $($script:forge)"
    }

    $script:cargoTarget = Join-Path $repo 'target/forge-validation/cargo'
    $script:forgeTarget = Join-Path $repo 'target/forge-validation/forge'
    $env:CARGO_TARGET_DIR = $script:cargoTarget

    Measure-ForgeStep 'Cargo first build' { cargo build -p cairn-core }
    Measure-ForgeStep 'Cargo second build' { cargo build -p cairn-core }
    Measure-ForgeStep 'Forge first build' { & $xtask forge build -p cairn-core }
    Measure-ForgeStep 'Forge second build' { & $xtask forge build -p cairn-core }
    Measure-ForgeStep 'Cargo nextest' { cargo nextest run -p cairn-core }
    Measure-ForgeStep 'Forge fast tests' { & $xtask forge test -p cairn-core }

    Compare-TestInventory -Label 'wrapper cairn-core' -Packages @('cairn-core') -UseWrapper

    $env:FORGE_EXPERIMENTAL_WINDOWS = '1'
    $env:FORGE_STORE = Join-Path $repo 'target/forge-validation/store'
    $env:CARGO_TARGET_DIR = $script:forgeTarget

    Measure-ForgeStep 'Forge release build' {
        & $script:forge build --no-llvm-fallback --locked --release -p cairn-service -p cairn-cli -p cairn-worker -p cairn-app -p cairn-setup-bin -p cairn-install-guard -p xtask --features xtask/package
    }
    Compare-TestInventory -Label 'engine' -Packages @(
        'cairn-protocol', 'cairn-core', 'cairn-ntfs', 'cairn-content', 'cairn-client', 'cairn-worker'
    )
    Compare-TestInventory -Label 'service/tooling' -Packages @(
        'cairn-service', 'cairn-cli', 'xtask'
    ) -Features @('xtask/bench', 'xtask/package', 'xtask/desktop-tests')
    Compare-TestInventory -Label 'desktop/setup' -Packages @(
        'cairn-i18n', 'cairn-desktop', 'cairn-native', 'cairn-maintenance',
        'cairn-host', 'cairn-setup', 'cairn-app', 'nsh-icon', 'cairn-setup-bin', 'cairn-install-guard'
    ) -Features @('cairn-setup/gui')

    $output = & $xtask forge build -p cairn-forge-missing-package 2>&1 | Out-String
    if (!$LASTEXITCODE -or $output -notmatch 'cairn-forge-missing-package') {
        throw "Expected a missing-package failure: $output"
    }
    Write-Host "Expected Forge failure propagated with exit code $LASTEXITCODE"
    exit 0
} finally {
    $env:CARGO_TARGET_DIR = $previousTarget
    $env:FORGE_STORE = $previousStore
    $env:FORGE_EXPERIMENTAL_WINDOWS = $previousExperimental
    Pop-Location
}
