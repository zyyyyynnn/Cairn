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
function Invoke-CairnTool([string]$exe, [string[]]$arguments, [bool]$localStore) {
    $start = [Diagnostics.ProcessStartInfo]::new($exe)
    $start.WorkingDirectory = $root
    if ($localStore) {
        foreach ($name in @($start.Environment.Keys) -like 'FORGE_STORE_S3_*') {
            [void]$start.Environment.Remove($name)
        }
    }
    foreach ($argument in $arguments) { $start.ArgumentList.Add($argument) }
    $process = [Diagnostics.Process]::Start($start)
    $process.WaitForExit()
    if ($process.ExitCode) { exit $process.ExitCode }
}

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
    $build = @('build', '--profile', $profile, '--no-llvm-fallback', '--locked', '-p', 'xtask', '--bin', 'CairnXtask') + $features
    Invoke-CairnTool (Join-Path $env:FORGE_HOME 'bin/forge.exe') $build $true

    $localStore = $false
    if ($env:GITHUB_EVENT_NAME -eq 'pull_request' -and $env:FORGE_STORE_S3_BUCKET -and
        ($args[0] -eq 'ci-build' -or ($args[0] -eq 'ci-verify' -and $args[1] -ne 'wrapper'))) {
        $changed = git diff --name-only --no-renames 'HEAD^1' HEAD -- forge-toolchain.toml rust-toolchain.toml
        if ($LASTEXITCODE) { throw 'Unable to compare the trusted base toolchain' }
        if ($changed) {
            $localStore = $true
            Write-Host "Forge store: local only. PR toolchain differs from the trusted base ($($changed -join ', '))."
        }
    }
    $dir = if ($profile -eq 'dev') { 'debug' } else { 'release' }
    Invoke-CairnTool (Join-Path $env:CARGO_TARGET_DIR "$dir/CairnXtask.exe") $args $localStore
    exit 0
} finally {
    Pop-Location
}
