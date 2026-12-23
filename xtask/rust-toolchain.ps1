# SPDX-License-Identifier: Apache-2.0
$ErrorActionPreference = 'Stop'
$config = Get-Content -Raw -LiteralPath (Join-Path $PSScriptRoot '../rust-toolchain.toml')
if ($config -notmatch '(?m)^channel\s*=\s*"(\d+\.\d+\.\d+)"') { throw 'Expected a pinned Rust release' }
$pin = $Matches[1]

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
