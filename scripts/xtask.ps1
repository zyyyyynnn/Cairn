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
$env:FORGE_STORE_S3_PREFIX = 'forge'
$env:FORGE_STORE_S3_REGION = 'auto'
if (!$env:FORGE_STORE) { $env:FORGE_STORE = Join-Path $root 'target/forge/store' }
if (!$env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR = Join-Path $root 'target/forge/target' }
Push-Location $root
try {
    $features = @(switch ($args[0]) {
        'ci-verify' { if ($args[1] -in 'ui','windows') { '--features'; 'desktop-tests' } }
        'test-desktop' { '--features'; 'desktop-tests' }
        'bench-query' { '--features'; 'bench' }
        'ci-release' { '--features'; 'package' }
        'package' { '--features'; 'package' }
        'cache' { if ($args -contains '--remote') { '--features'; 'cache' } }
    })
    $profile = if ($args[0] -eq 'bench-query') { 'release' } else { 'dev' }
    $build = [Diagnostics.ProcessStartInfo]::new((Join-Path $env:FORGE_HOME 'bin/forge.exe'))
    $build.WorkingDirectory = $root
    foreach ($name in @($build.Environment.Keys) -like 'FORGE_STORE_S3_*') {
        [void]$build.Environment.Remove($name)
    }
    foreach ($arg in @('build', '--profile', $profile, '--no-llvm-fallback', '--locked', '-p', 'xtask', '--bin', 'CairnXtask') + $features) {
        $build.ArgumentList.Add($arg)
    }
    $compiler = [Diagnostics.Process]::Start($build)
    $compiler.WaitForExit()
    if ($compiler.ExitCode) { exit $compiler.ExitCode }
    $dir = if ($profile -eq 'dev') { 'debug' } else { 'release' }
    & (Join-Path $env:CARGO_TARGET_DIR "$dir/CairnXtask.exe") @args
    exit $LASTEXITCODE
} finally {
    Pop-Location
}
