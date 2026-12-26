# SPDX-License-Identifier: Apache-2.0
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
if ($args[0] -eq 'classify-changes') {
    & (Join-Path $root 'xtask/changes.ps1')
    exit 0
}
if (!$env:FORGE_HOME) {
    $pin = Get-Content -Raw (Join-Path $root 'forge-toolchain.toml')
    if ($pin -notmatch '(?m)^version = "([^"]+)"') { throw 'Missing pinned Forge version' }
    $env:FORGE_HOME = Join-Path $root "target/tools/forge-v$($Matches[1])"
}
$env:PATH = "$(Join-Path $env:FORGE_HOME bin);$env:PATH"
$env:FORGE_EXPERIMENTAL_WINDOWS = '1'
$env:FORGE_NO_LLVM_FALLBACK = '1'
$env:FORGE_LTO = 'local'
$env:FORGE_TURBO = '1'
$env:FORGE_LINKER = 'lld'
$env:FORGE_STORE_INCREMENTAL = '1'
$env:FORGE_STORE_INCR_MAX_SIZE = '192M'
Remove-Item Env:\FORGE_LAZY_LIBS -ErrorAction SilentlyContinue
$env:FORGE_STORE_S3_PREFIX = 'forge'
$env:FORGE_STORE_S3_REGION = 'auto'
if (!$env:FORGE_STORE) { $env:FORGE_STORE = Join-Path $root 'target/forge/store' }
if (!$env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR = Join-Path $root 'target/forge/target' }
$forge = Join-Path $env:FORGE_HOME 'bin/forge.exe'
$warming = $args[0] -eq 'cache' -and $args[1] -eq 'warm'
$cacheCommand = $args[0] -eq 'cache' -and !$warming
$devRustflagsEnv = 'CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_RUSTFLAGS'
$devRustflags = '-Clink-arg=/Brepro -Clink-arg=/DEBUG:NONE'

function Resolve-LlvmAr([string]$toolchainName) {
    if ($env:AR_x86_64_pc_windows_msvc -and (Test-Path -LiteralPath $env:AR_x86_64_pc_windows_msvc -PathType Leaf)) {
        return $env:AR_x86_64_pc_windows_msvc
    }
    $onPath = Get-Command 'llvm-ar' -ErrorAction SilentlyContinue
    if ($onPath -and $onPath.Source) { return $onPath.Source }
    foreach ($candidate in @(
        'C:\Program Files\LLVM\bin\llvm-ar.exe',
        'C:\Program Files\Microsoft Visual Studio\2022\Enterprise\VC\Tools\Llvm\x64\bin\llvm-ar.exe',
        'C:\Program Files\Microsoft Visual Studio\2022\Community\VC\Tools\Llvm\x64\bin\llvm-ar.exe'
    )) {
        if (Test-Path -LiteralPath $candidate -PathType Leaf) { return $candidate }
    }
    $rustupHome = if ($env:RUSTUP_HOME) { $env:RUSTUP_HOME } else { Join-Path $env:USERPROFILE '.rustup' }
    $sysrootAr = Join-Path $rustupHome "toolchains\$toolchainName-x86_64-pc-windows-msvc\lib\rustlib\x86_64-pc-windows-msvc\bin\llvm-ar.exe"
    if (Test-Path -LiteralPath $sysrootAr -PathType Leaf) { return $sysrootAr }
    $toolchains = Join-Path $rustupHome 'toolchains'
    if (Test-Path -LiteralPath $toolchains -PathType Container) {
        foreach ($dir in Get-ChildItem -LiteralPath $toolchains -Directory) {
            $candidate = Join-Path $dir.FullName 'lib\rustlib\x86_64-pc-windows-msvc\bin\llvm-ar.exe'
            if (Test-Path -LiteralPath $candidate -PathType Leaf) { return $candidate }
        }
    }
    return $null
}

function Invoke-CairnTool([string]$exe, [string[]]$arguments, [string]$targetOverride = '', [string]$rustflagsOverride = '') {
    $start = [Diagnostics.ProcessStartInfo]::new($exe)
    $start.WorkingDirectory = $root
    $start.Environment['RUSTUP_TOOLCHAIN'] = $toolchain
    if ($targetOverride) {
        $start.Environment['CARGO_TARGET_DIR'] = $targetOverride
    }
    if ($rustflagsOverride -eq 'remove') {
        [void]$start.Environment.Remove($devRustflagsEnv)
    } elseif ($rustflagsOverride) {
        $start.Environment[$devRustflagsEnv] = $rustflagsOverride
    }
    if ($exe -eq $forge) {
        [void]$start.Environment.Remove('CAIRN_BUNDLE_TOKEN')
        if ($cacheCommand) {
            foreach ($name in @($start.Environment.Keys) -like 'FORGE_STORE_S3_*') {
                [void]$start.Environment.Remove($name)
            }
        }
    }
    # Forge's adaptive frontend still sees four cores while remote reads overlap.
    $buildOrTest = switch ($arguments[0]) {
        'ci-verify' { $arguments[1] -in 'engine', 'desktop', 'engine-quality', 'desktop-quality', 'ui', 'windows', 'bindings' }
        'cache' { $warming }
        'forge' { $arguments[1] -in 'build', 'test' }
        default { $arguments[0] -in 'ci-build', 'ci-bundles', 'test-desktop', 'bench-query' }
    }
    if ($buildOrTest -and $start.Environment['FORGE_STORE_S3_BUCKET'] -and
        !$env:FORGE_JOBS -and !$env:CARGO_BUILD_JOBS -and [Environment]::ProcessorCount -eq 4) {
        $start.Environment['FORGE_JOBS'] = '8'
    }
    foreach ($argument in $arguments) { $start.ArgumentList.Add($argument) }
    $measure = ($env:GITHUB_ACTIONS -or $env:CAIRN_TIMINGS) -and
        !$env:FORGE_TIMINGS_LOG -and !$cacheCommand -and $arguments[0] -ne 'store'
    if ($measure) {
        $log = [IO.Path]::GetTempFileName()
        $start.Environment['FORGE_TIMINGS_LOG'] = $log
    }
    try {
        $process = [Diagnostics.Process]::Start($start)
        $process.WaitForExit()
        if ($measure -and (Get-Item $log).Length) {
            & $forge timings --from-log $log --top 8
        }
        if ($process.ExitCode) { exit $process.ExitCode }
    } finally {
        if ($measure) { Remove-Item -LiteralPath $log }
    }
}

Push-Location $root
try {
    $toolchain = & (Join-Path $root 'xtask/rust-toolchain.ps1')
    if ($env:GITHUB_ACTIONS) { Write-Host "Rust toolchain: $toolchain" }
    $llvmAr = Resolve-LlvmAr $toolchain
    if ($llvmAr) {
        $env:AR_x86_64_pc_windows_msvc = $llvmAr
        Remove-Item Env:\ARFLAGS_x86_64_pc_windows_msvc -ErrorAction SilentlyContinue
    } else {
        $env:ARFLAGS_x86_64_pc_windows_msvc = '/Brepro'
    }
    $needsGates = switch ($args[0]) {
        'check' { $true }
        'verify' { $true }
        'ci-release' { $true }
        'package' { $true }
        'ci-verify' { $args[1] -in 'docs', 'repository', 'quality', 'engine-quality', 'automation' }
        'cache' { $warming -and $args[2] -eq 'quality-engine' }
        default { $args[0] -like 'check-*' }
    }
    $features = @(
        if (!$needsGates) { '--no-default-features' }
        switch ($args[0]) {
            'ci-verify' { if ($args[1] -in 'ui','windows') { '--features'; 'desktop-tests' } }
            'test-desktop' { '--features'; 'desktop-tests' }
            'bench-query' { '--features'; 'bench' }
            'ci-release' { '--features'; 'package' }
            'package' { '--features'; 'package' }
            'cache' {
                if ($args -contains '--remote') { '--features'; 'cache' }
                if ($warming -and $args[2] -eq 'nsh-ui') { '--features'; 'desktop-tests' }
            }
        }
    )
    $profile = if ($args[0] -eq 'bench-query') { 'release' } else { 'dev' }
    $xtaskTarget = if ($profile -eq 'dev') {
        Join-Path (Split-Path -Parent $env:CARGO_TARGET_DIR) 'xtask-target'
    } else {
        $env:CARGO_TARGET_DIR
    }
    $bootstrapFlags = if ($profile -eq 'dev') { $devRustflags } else { 'remove' }
    $build = @('build', '--profile', $profile, '--no-llvm-fallback', '--locked', '-p', 'xtask', '--bin', 'CairnXtask') + $features
    Invoke-CairnTool $forge $build $xtaskTarget $bootstrapFlags
    if ($env:GITHUB_ACTIONS -and $env:FORGE_STORE_S3_BUCKET -and $args[0] -ne 'cache') {
        Invoke-CairnTool $forge @('store', 'status')
    }

    $dir = if ($profile -eq 'dev') { 'debug' } else { 'release' }
    Invoke-CairnTool (Join-Path $xtaskTarget "$dir/CairnXtask.exe") $args '' 'remove'
    exit 0
} finally {
    Pop-Location
}
