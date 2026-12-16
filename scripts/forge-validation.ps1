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

$repo = Split-Path -Parent $PSScriptRoot
$previousTarget = $env:CARGO_TARGET_DIR
Push-Location -LiteralPath $repo
try {
    cargo build --locked -p xtask --target-dir (Join-Path $repo 'target')
    if ($LASTEXITCODE) { throw 'Cannot build xtask' }
    $xtask = Join-Path $repo 'target/debug/CairnXtask.exe'
    $env:CARGO_TARGET_DIR = Join-Path $repo 'target/forge-validation/cargo'

    Measure-ForgeStep 'Cargo first build' { cargo build -p cairn-core }
    Measure-ForgeStep 'Cargo second build' { cargo build -p cairn-core }
    Measure-ForgeStep 'Forge first build' { & $xtask forge build -p cairn-core }
    Measure-ForgeStep 'Forge second build' { & $xtask forge build -p cairn-core }
    Measure-ForgeStep 'Cargo nextest' { cargo nextest run -p cairn-core }
    Measure-ForgeStep 'Forge fast tests' { & $xtask forge test -p cairn-core }

    $inventory = cargo nextest list -p cairn-core --message-format json | ConvertFrom-Json -AsHashtable
    if ($LASTEXITCODE) { throw 'Cannot list nextest tests' }
    $expected = @(foreach ($suite in $inventory['rust-suites'].Values) {
        foreach ($name in $suite.testcases.Keys) { "$($suite['binary-id']) $name" }
    })
    $actual = @(& $xtask forge test -p cairn-core --list | Where-Object { $_ -cmatch '^cairn-core(?:::\S+)?\s+' })
    if ($LASTEXITCODE) { throw 'Cannot list Forge tests' }
    if (!$expected.Count) { throw 'Empty nextest inventory' }
    $delta = Compare-Object ($expected | Sort-Object -CaseSensitive) $actual -CaseSensitive
    if ($delta) { throw "Test inventories differ: $($delta | Out-String)" }
    Write-Host "Test inventories match: $($expected.Count) tests"

    $output = & $xtask forge build -p cairn-forge-missing-package 2>&1 | Out-String
    if (!$LASTEXITCODE -or $output -notmatch 'cairn-forge-missing-package') {
        throw "Expected a missing-package failure: $output"
    }
    Write-Host "Expected Forge failure propagated with exit code $LASTEXITCODE"
    exit 0
} finally {
    $env:CARGO_TARGET_DIR = $previousTarget
    Pop-Location
}
