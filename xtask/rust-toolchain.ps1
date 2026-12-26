# SPDX-License-Identifier: Apache-2.0
$ErrorActionPreference = 'Stop'
$config = Get-Content -Raw -LiteralPath (Join-Path $PSScriptRoot '../rust-toolchain.toml')
if ($config -notmatch '(?m)^channel\s*=\s*"(\d+\.\d+\.\d+)"') { throw 'Expected a pinned Rust release' }
$pin = $Matches[1]

$rustupHome = if ($env:RUSTUP_HOME) { $env:RUSTUP_HOME } else { Join-Path $env:USERPROFILE '.rustup' }
$toolchainsDir = Join-Path $rustupHome 'toolchains'
function Resolve-RustChannel {
    if ($IsWindows -and (Test-Path -LiteralPath $toolchainsDir -PathType Container)) {
        $stableRustc = Join-Path $toolchainsDir 'stable-x86_64-pc-windows-msvc/bin/rustc.exe'
        if (Test-Path -LiteralPath $stableRustc -PathType Leaf) {
            $version = & $stableRustc --version
            if ($LASTEXITCODE -eq 0 -and $version.StartsWith("rustc $pin ")) { return 'stable' }
        }
        $pinnedRustc = Join-Path $toolchainsDir "$pin-x86_64-pc-windows-msvc/bin/rustc.exe"
        if (Test-Path -LiteralPath $pinnedRustc -PathType Leaf) { return $pin }
    }

    # Listing toolchains can install the project override before we choose a compiler.
    $autoInstall = $env:RUSTUP_AUTO_INSTALL
    try {
        $env:RUSTUP_AUTO_INSTALL = '0'
        $installed = rustup toolchain list
        if ($LASTEXITCODE) { throw 'Cannot list Rust toolchains' }
    } finally {
        $env:RUSTUP_AUTO_INSTALL = $autoInstall
    }

    # Forge includes the absolute rustc path in every unit key.
    if ($installed -match '^stable-') {
        $version = rustup run stable rustc --version
        if ($LASTEXITCODE) { throw 'Cannot identify the installed stable compiler' }
        if ($version.StartsWith("rustc $pin ")) { return 'stable' }
    }

    if (!($installed -match "^$([regex]::Escape($pin))-")) {
        rustup toolchain install --no-self-update --no-update | Out-Host
        if ($LASTEXITCODE) { throw "Cannot install Rust $pin" }
    }
    return $pin
}

$channel = Resolve-RustChannel
if ($IsWindows -and !$env:AR_x86_64_pc_windows_msvc -and !$env:ARFLAGS_x86_64_pc_windows_msvc) {
    $llvm = Get-Command llvm-ar.exe -CommandType Application -ErrorAction SilentlyContinue | Select-Object -First 1
    if ($llvm) {
        $env:AR_x86_64_pc_windows_msvc = $llvm.Source
    } else {
        foreach ($name in @($channel, $pin)) {
            $archiver = Join-Path $toolchainsDir "$name-x86_64-pc-windows-msvc/lib/rustlib/x86_64-pc-windows-msvc/bin/llvm-ar.exe"
            if (Test-Path -LiteralPath $archiver -PathType Leaf) {
                $env:AR_x86_64_pc_windows_msvc = $archiver
                break
            }
        }
        if (!$env:AR_x86_64_pc_windows_msvc) { $env:ARFLAGS_x86_64_pc_windows_msvc = '/Brepro' }
    }
}
return $channel
