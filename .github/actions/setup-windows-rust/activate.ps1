# SPDX-License-Identifier: Apache-2.0
param([Parameter(Mandatory)][int]$Installer)
$ErrorActionPreference = 'Stop'

$worker = Get-Process -Id $Installer -ErrorAction Ignore
if ($worker) { $worker.WaitForExit() }
$tools = Get-Content -Raw -LiteralPath "$env:RUNNER_TEMP/tools-$Installer.json" | ConvertFrom-Json
if ($tools.Error) { throw $tools.Error }

$cargo = Join-Path $env:RUNNER_TEMP 'cargo'
$bin = Join-Path $cargo 'bin'
$store = Join-Path $env:RUNNER_TEMP 'forge-store'
# Forge store status sums the entire event log, including transfers by previous runners.
$stats = Join-Path $store 'v2/stats.log'
if (Test-Path -LiteralPath $stats) { Remove-Item -LiteralPath $stats }
New-Item -ItemType Directory -Force -Path $bin, "$cargo/registry/cache", "$cargo/registry/index", $store | Out-Null
@(
    "CAIRN_COLD_RUN=$env:CAIRN_COLD_RUN"
    "CAIRN_RUST_CHANNEL=$($tools.Channel)"
    "RUSTUP_HOME=$($tools.RustupHome)"
    "FORGE_HOME=$($tools.ForgeHome)"
    "FORGE_STORE=$store"
    "CARGO_HOME=$cargo"
    if ($tools.Archiver) { "AR_x86_64_pc_windows_msvc=$($tools.Archiver)" }
    if ($tools.Flags) { "ARFLAGS_x86_64_pc_windows_msvc=$($tools.Flags)" }
) | Add-Content -LiteralPath $env:GITHUB_ENV
@($bin) + $tools.Bin | Add-Content -LiteralPath $env:GITHUB_PATH
