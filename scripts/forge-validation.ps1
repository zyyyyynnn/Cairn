# SPDX-License-Identifier: Apache-2.0
param(
    [ValidateSet('All', 'Wrapper', 'Release', 'Engine', 'Service', 'Desktop')]
    [string]$Stage = 'All',
    [ValidateSet('Both', 'Cargo', 'Forge')]
    [string]$Inventory = 'Both'
)

$ErrorActionPreference = 'Stop'
if ($Inventory -ne 'Both' -and $Stage -in 'Wrapper','Release','All') {
    throw 'Choose Engine, Service or Desktop to export a single inventory.'
}
$repo = Split-Path -Parent $PSScriptRoot
if ($Inventory -ne 'Cargo') {
    if (!$env:FORGE_HOME) { throw 'Set $env:FORGE_HOME = ./scripts/install-forge.ps1 first.' }
    $homeDir = [IO.Path]::GetFullPath($env:FORGE_HOME, $repo)
    $forge = Join-Path $homeDir 'bin/forge.exe'
    if (!(Test-Path -LiteralPath $forge)) { throw "Missing Forge executable at $forge" }
}

function Measure-ForgeStep([string]$StepName, [scriptblock]$Action) {
    Write-Host "Starting $StepName"
    $watch = [Diagnostics.Stopwatch]::StartNew()
    & $Action
    if ($LASTEXITCODE) { throw "$StepName failed with exit code $LASTEXITCODE" }
    $timing = "{0}: {1:N2}s" -f $StepName, $watch.Elapsed.TotalSeconds
    Write-Host $timing
    if ($env:GITHUB_STEP_SUMMARY) { Add-Content -LiteralPath $env:GITHUB_STEP_SUMMARY -Value "- $timing" }
}

function Test-Inventory([string]$Label, [string[]]$Packages, [string[]]$Features = @(), [switch]$Wrapper, [string]$Xtask = '') {
    $options = @(foreach ($package in $Packages) { '-p'; $package })
    if ($Features.Count) { $options += @('--features', ($Features -join ',')) }
    $reference = Join-Path $reports "$Label.Cargo.tests"
    if ($Inventory -ne 'Forge') {
        $env:CARGO_TARGET_DIR = if ($Inventory -eq 'Both') { Join-Path $root 'llvm' } else { $root }
        $env:RUSTC_WRAPPER = $previous.RUSTC_WRAPPER
        Measure-ForgeStep "Cargo nextest inventory ($Label)" {
            $json = & cargo nextest list --locked @options --message-format json
            if ($LASTEXITCODE) { throw "Cannot list nextest tests for $Label" }
            $suites = ($json -join [Environment]::NewLine | ConvertFrom-Json -AsHashtable)['rust-suites']
            $expected = @(foreach ($suite in $suites.Values) {
                foreach ($name in $suite.testcases.Keys) { "$($suite['binary-id']) $name" }
            })
            if (!$expected.Count) { throw "Empty nextest inventory for $Label" }
            $expected | Sort-Object -CaseSensitive | Set-Content -LiteralPath $reference
        }
    }
    if ($Inventory -eq 'Cargo') { return }

    $env:RUSTC_WRAPPER = $null
    $env:CARGO_TARGET_DIR = $root
    Measure-ForgeStep "Forge inventory ($Label)" {
        if ($Wrapper) {
            $lines = & $Xtask forge test --list --include-ignored @options
        } else {
            $lines = & $forge test --fast --locked --no-llvm-fallback --include-ignored --list @options
        }
        if ($LASTEXITCODE) { throw "Cannot list Forge tests for $Label" }
        $prefix = ($Packages | ForEach-Object { [regex]::Escape($_) }) -join '|'
        $actual = @($lines | Where-Object { $_ -cmatch "^(?:$prefix)(?:::\S+)?\s+" })
        if (!$actual.Count) { throw "Empty Forge inventory for $Label" }
        $actual = $actual | Sort-Object -CaseSensitive
        if ($Inventory -eq 'Forge') {
            $actual | Set-Content -LiteralPath (Join-Path $reports "$Label.Forge.tests")
            return
        }
        $expected = Get-Content -LiteralPath $reference
        $delta = Compare-Object $expected $actual -CaseSensitive
        if ($delta) { throw "Test inventories differ for $Label. $($delta | Out-String)" }
        Write-Host "Test inventories match for $Label ($($expected.Count) tests)"
    }
}

function Test-ForgeWrapper {
    $env:CARGO_TARGET_DIR = Join-Path $repo 'target'
    Measure-ForgeStep 'Build xtask' { cargo build --locked -p xtask }
    $xtask = Join-Path $repo 'target/debug/CairnXtask.exe'
    $env:CARGO_TARGET_DIR = Join-Path $root 'llvm'
    Measure-ForgeStep 'Cargo first build' { cargo build --locked -p cairn-core }
    Measure-ForgeStep 'Cargo second build' { cargo build --locked -p cairn-core }
    Measure-ForgeStep 'Forge first build' { & $xtask forge build -p cairn-core }
    Measure-ForgeStep 'Forge second build' { & $xtask forge build -p cairn-core }
    Measure-ForgeStep 'Cargo nextest' { cargo nextest run --locked -p cairn-core }
    Measure-ForgeStep 'Forge fast tests' { & $xtask forge test -p cairn-core }
    Test-Inventory 'Wrapper' @('cairn-core') -Wrapper -Xtask $xtask
    $output = & $xtask forge build -p cairn-forge-missing-package 2>&1 | Out-String
    if (!$LASTEXITCODE -or $output -notmatch 'cairn-forge-missing-package') {
        throw "Expected a missing-package failure. $output"
    }
    Write-Host "Expected Forge failure propagated with exit code $LASTEXITCODE"
}

$previous = @{}
foreach ($key in 'CARGO_TARGET_DIR','RUSTC_WRAPPER','FORGE_HOME','FORGE_STORE','FORGE_EXPERIMENTAL_WINDOWS','FORGE_NO_LLVM_FALLBACK') {
    $previous[$key] = [Environment]::GetEnvironmentVariable($key)
}
Push-Location -LiteralPath $repo
try {
    $root = Join-Path $repo 'target/forge-validation'
    if ($env:GITHUB_ACTIONS -eq 'true') { $root = Join-Path $repo 'target' }
    New-Item -ItemType Directory -Path $root -Force | Out-Null
    $reports = if ($env:GITHUB_ACTIONS -eq 'true') { $env:RUNNER_TEMP } else { $root }
    if ($Inventory -ne 'Cargo') {
        $env:FORGE_HOME = $homeDir
        $env:FORGE_EXPERIMENTAL_WINDOWS = '1'
        $env:FORGE_NO_LLVM_FALLBACK = '1'
        if (!$env:FORGE_STORE) { $env:FORGE_STORE = Join-Path $repo 'target/forge/store' }
    }
    if ($Stage -in 'All','Wrapper') { Test-ForgeWrapper }
    if ($Stage -in 'All','Release') {
        $env:RUSTC_WRAPPER = $null
        $env:CARGO_TARGET_DIR = $root
        Measure-ForgeStep 'Forge release build' {
            & $forge build --no-llvm-fallback --locked --release -p cairn-service -p cairn-cli -p cairn-worker -p cairn-app -p cairn-setup-bin -p cairn-install-guard -p xtask --features xtask/package
        }
    }
    if ($Stage -in 'All','Engine') {
        Test-Inventory 'Engine' @('cairn-protocol', 'cairn-core', 'cairn-ntfs', 'cairn-content', 'cairn-client', 'cairn-worker')
    }
    if ($Stage -in 'All','Service') {
        Test-Inventory 'Service' @('cairn-service', 'cairn-cli', 'xtask') @('xtask/cache', 'xtask/bench', 'xtask/package', 'xtask/desktop-tests')
    }
    if ($Stage -in 'All','Desktop') {
        Test-Inventory 'Desktop' @(
            'cairn-i18n', 'cairn-desktop', 'cairn-native', 'cairn-maintenance',
            'cairn-host', 'cairn-setup', 'cairn-app', 'nsh-icon', 'cairn-setup-bin', 'cairn-install-guard'
        ) @('cairn-setup/gui')
    }
} finally {
    foreach ($key in $previous.Keys) { [Environment]::SetEnvironmentVariable($key, $previous[$key]) }
    Pop-Location
}
exit 0
