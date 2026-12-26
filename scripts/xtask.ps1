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
$env:FORGE_LTO = '0'
$env:FORGE_TURBO = '1'
$env:FORGE_LINKER = 'lld'
Remove-Item Env:\FORGE_LAZY_LIBS -ErrorAction SilentlyContinue
$env:FORGE_STORE_S3_PREFIX = 'forge'
$env:FORGE_STORE_S3_REGION = 'auto'
if (!$env:FORGE_STORE) { $env:FORGE_STORE = Join-Path $root 'target/forge/store' }
if (!$env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR = Join-Path $root 'target/forge/target' }
if ($IsWindows -and !$env:CFLAGS_x86_64_pc_windows_msvc -and !$env:CC -and !$env:CC_x86_64_pc_windows_msvc) {
    $target = [IO.Path]::GetFullPath($env:CARGO_TARGET_DIR, $root)
    $env:CC_SHELL_ESCAPED_FLAGS = '1'
    $env:CFLAGS_x86_64_pc_windows_msvc = "/experimental:deterministic `"/pathmap:$target=target`" `"/pathmap:$root=cairn`""
}
$forge = Join-Path $env:FORGE_HOME 'bin/forge.exe'
$warming = $args[0] -eq 'cache' -and $args[1] -eq 'warm'
$cacheCommand = $args[0] -eq 'cache' -and !$warming
$devRustflagsEnv = 'CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_RUSTFLAGS'
$devRustflags = '-Clink-arg=/Brepro -Clink-arg=/DEBUG:NONE'

function Invoke-CairnTool([string]$exe, [string[]]$arguments, [string]$targetOverride = '', [string]$rustflagsOverride = '') {
    $start = [Diagnostics.ProcessStartInfo]::new($exe)
    $start.WorkingDirectory = $root
    $start.Environment['RUSTUP_TOOLCHAIN'] = $toolchain
    if ($targetOverride) {
        $start.Environment['CARGO_TARGET_DIR'] = $targetOverride
    }
    if ($rustflagsOverride -eq 'remove') {
        [void]$start.Environment.Remove($devRustflagsEnv)
        [void]$start.Environment.Remove('FORGE_CODEGEN_THREADS')
    } elseif ($rustflagsOverride) {
        $start.Environment[$devRustflagsEnv] = $rustflagsOverride
        $start.Environment['FORGE_CODEGEN_THREADS'] = '1'
    }
    if ($exe -eq $forge) {
        [void]$start.Environment.Remove('CAIRN_BUNDLE_TOKEN')
        if ($cacheCommand) {
            foreach ($name in @($start.Environment.Keys) -like 'FORGE_STORE_S3_*') {
                [void]$start.Environment.Remove($name)
            }
        }
    }
    foreach ($argument in $arguments) { $start.ArgumentList.Add($argument) }
    $measure = ($env:GITHUB_ACTIONS -or $env:CAIRN_TIMINGS) -and
        !$env:FORGE_TIMINGS_LOG -and !$cacheCommand -and $arguments[0] -ne 'store'
    if ($measure) {
        $log = [IO.Path]::GetTempFileName()
        $start.Environment['FORGE_TIMINGS_LOG'] = $log
        $start.Environment['FORGE_EXPLAIN_MISSES'] = '1'
        if ($exe -ne $forge -and $arguments[0] -eq 'ci-verify' -and $arguments[1] -in 'ui','desktop','engine') {
            $trace = [IO.Directory]::CreateTempSubdirectory().FullName
            $start.Environment['FORGE_KEY_TRACE'] = $trace
        }
        if ($exe -eq $forge) { $start.Environment['FORGE_TRACE'] = 'front' }
    }
    try {
        $process = [Diagnostics.Process]::Start($start)
        $process.WaitForExit()
        if ($measure -and (Get-Item $log).Length) {
            & $forge timings --from-log $log --top 8
            if ($exe -ne $forge) {
                if ($trace) {
                    $baseDir = if ($arguments[1] -eq 'ui') { Join-Path $root 'desktop/target' } else { $env:CARGO_TARGET_DIR }
                    & "$PSScriptRoot/native-inputs.ps1" $trace $log $baseDir
                    if ($arguments[1] -in 'desktop','engine') {
                        $sample = [IO.Directory]::CreateTempSubdirectory().FullName
                        $env:FORGE_KEY_TRACE = $sample
                        $env:FORGE_TIMINGS_LOG = Join-Path $sample 'units.tsv'
                        $env:RUSTUP_TOOLCHAIN = $toolchain
                        $env:CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_RUSTFLAGS = $devRustflags
                        $env:FORGE_CODEGEN_THREADS = '1'
                        if ($arguments[1] -eq 'desktop') {
                            Remove-Item Env:AR_x86_64_pc_windows_msvc -ErrorAction SilentlyContinue
                            $env:ARFLAGS_x86_64_pc_windows_msvc = '/Brepro'
                            $dir = Join-Path $sample 'target'
                        } else {
                            $dir = Join-Path $env:USERPROFILE 'native-probe'
                        }
                        $env:CARGO_TARGET_DIR = $dir
                        $env:CFLAGS_x86_64_pc_windows_msvc = "/experimental:deterministic `"/pathmap:$dir=target`""
                        & $forge build -p zstd-safe --locked --no-llvm-fallback --quiet
                        if ($LASTEXITCODE) { throw 'Native probe failed' }
                        & "$PSScriptRoot/native-inputs.ps1" $sample $env:FORGE_TIMINGS_LOG $dir
                    }
                }
                $misses = foreach ($line in [IO.File]::ReadLines($log)) {
                    $unit = $line.Split("`t")
                    if ($unit[0] -eq 'unit' -and $unit[6] -eq 'miss') {
                        [pscustomobject]@{ Crate = $unit[1]; Reason = $unit[8]; Duration = [long]$unit[5] - [long]$unit[4] }
                    }
                }
                $misses | Group-Object Reason | ForEach-Object {
                    $slowest = $_.Group | Sort-Object Duration -Descending | Select-Object -First 5 -ExpandProperty Crate
                    Write-Host "Forge misses ($($_.Count)) $($_.Name) — $($slowest -join ', ')"
                }
            }
        }
        if ($process.ExitCode) { exit $process.ExitCode }
    } finally {
        if ($measure) { Remove-Item -LiteralPath $log }
    }
}

Push-Location $root
try {
    $toolchain = & (Join-Path $root 'xtask/rust-toolchain.ps1')
    if ($env:GITHUB_ACTIONS -or $env:CAIRN_TIMINGS) {
        $archiver = if ($env:AR_x86_64_pc_windows_msvc) { Split-Path $env:AR_x86_64_pc_windows_msvc -Leaf } else { "MSVC lib $env:ARFLAGS_x86_64_pc_windows_msvc" }
        Write-Host "Rust toolchain: $toolchain, native archiver: $archiver"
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

    $dir = if ($profile -eq 'dev') { 'debug' } else { 'release' }
    Invoke-CairnTool (Join-Path $xtaskTarget "$dir/CairnXtask.exe") $args '' 'remove'
    exit 0
} finally {
    Pop-Location
}
