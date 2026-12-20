# SPDX-License-Identifier: Apache-2.0
param(
    [string]$ToolsDir = (Join-Path (Split-Path -Parent $PSScriptRoot) 'target/tools')
)
$ErrorActionPreference = 'Stop'
$pin = @{}
foreach ($line in Get-Content -LiteralPath (Join-Path (Split-Path -Parent $PSScriptRoot) 'forge-toolchain.toml')) {
    if ($line -notmatch '^(version|asset|sha256) = "([a-zA-Z0-9._-]+)"
$destination = Join-Path $tools "forge-$version"
New-Item -ItemType Directory -Path $destination -Force | Out-Null
$file = Join-Path $tools $archive
Invoke-WebRequest "https://github.com/0xtlt/forge/releases/download/$version/$archive" -OutFile $file
try {
    if ((Get-FileHash -LiteralPath $file -Algorithm SHA256).Hash -ne $sha256) {
        throw "Checksum mismatch for $archive"
    }
    $tar = if ($env:SystemRoot) { Join-Path $env:SystemRoot 'System32\tar.exe' } else { '' }
    if (-not $tar -or -not (Test-Path -LiteralPath $tar)) { $tar = 'tar' }
    & $tar -xzf $file -C $destination
    if ($LASTEXITCODE) { throw "Cannot extract $archive" }
} finally {
    Remove-Item -LiteralPath $file -Force -ErrorAction SilentlyContinue
}
$destination) { throw "Invalid Forge pin: $line" }
    $pin.Add($Matches[1], $Matches[2])
}
$version = "v$($pin.version)"
$archive = $pin.asset
$sha256 = $pin.sha256
$tools = $ToolsDir
$destination = Join-Path $tools "forge-$version"
New-Item -ItemType Directory -Path $destination -Force | Out-Null
$file = Join-Path $tools $archive
Invoke-WebRequest "https://github.com/0xtlt/forge/releases/download/$version/$archive" -OutFile $file
try {
    if ((Get-FileHash -LiteralPath $file -Algorithm SHA256).Hash -ne $sha256) {
        throw "Checksum mismatch for $archive"
    }
    $tar = if ($env:SystemRoot) { Join-Path $env:SystemRoot 'System32\tar.exe' } else { '' }
    if (-not $tar -or -not (Test-Path -LiteralPath $tar)) { $tar = 'tar' }
    & $tar -xzf $file -C $destination
    if ($LASTEXITCODE) { throw "Cannot extract $archive" }
} finally {
    Remove-Item -LiteralPath $file -Force -ErrorAction SilentlyContinue
}
$destination
