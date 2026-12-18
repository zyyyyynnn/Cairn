# SPDX-License-Identifier: Apache-2.0
param(
    [string]$ToolsDir = (Join-Path (Split-Path -Parent $PSScriptRoot) 'target/tools')
)
$ErrorActionPreference = 'Stop'
$version = 'v0.2.2'
$archive = "forge-$version-x86_64-pc-windows-msvc.tar.gz"
$sha256 = '498938fe0ee80a2b966e993ce7a3a8f0b3a6944fc045124add14e7521526d3b1'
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
