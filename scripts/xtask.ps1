# SPDX-License-Identifier: Apache-2.0
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
if (!$env:FORGE_HOME) {
    $pin = Get-Content -Raw (Join-Path $root 'forge-toolchain.toml')
    if ($pin -notmatch '(?m)^version = "([^"]+)"') { throw 'Missing pinned Forge version' }
    $env:FORGE_HOME = Join-Path $root "target/tools/forge-v$($Matches[1])"
}
$env:PATH = "$(Join-Path $env:FORGE_HOME bin);$env:PATH"
$env:FORGE_EXPERIMENTAL_WINDOWS = '1'
$env:FORGE_NO_LLVM_FALLBACK = '1'
$env:FORGE_LTO = '1'
$env:FORGE_STORE_S3_PREFIX = 'forge'
$env:FORGE_STORE_S3_REGION = 'auto'
if (!$env:FORGE_STORE) { $env:FORGE_STORE = Join-Path $root 'target/forge/store' }
if (!$env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR = Join-Path $root 'target/forge/target' }
Push-Location $root
try {
    $features = switch ($args[0]) {
        'test-desktop' { '--features'; 'desktop-tests' }
        'bench-query' { '--features'; 'bench' }
        'package' { '--features'; 'package' }
    }
    if ($args[0] -eq 'cache' -and $args -contains '--remote') { $features = @('--features', 'cache') }
    $offline = $env:FORGE_OFFLINE
    try {
        $env:FORGE_OFFLINE = '1'
        & (Join-Path $env:FORGE_HOME 'bin/forge.exe') build --release --no-llvm-fallback --locked -p xtask --bin CairnXtask @features
        if ($LASTEXITCODE) { exit $LASTEXITCODE }
    } finally {
        $env:FORGE_OFFLINE = $offline
    }
    & (Join-Path $env:CARGO_TARGET_DIR 'release/CairnXtask.exe') @args
    exit $LASTEXITCODE
} finally {
    Pop-Location
}
