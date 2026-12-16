# SPDX-License-Identifier: Apache-2.0
$ErrorActionPreference = 'Stop'
$version = 'v0.2.2'
$archive = "forge-$version-x86_64-pc-windows-msvc.tar.gz"
$sha256 = '498938fe0ee80a2b966e993ce7a3a8f0b3a6944fc045124add14e7521526d3b1'
$tools = Join-Path (Split-Path -Parent $PSScriptRoot) 'target/tools'
$destination = Join-Path $tools "forge-$version"
New-Item -ItemType Directory -Path $destination -Force | Out-Null
$file = Join-Path $tools $archive
Invoke-WebRequest "https://github.com/0xtlt/forge/releases/download/$version/$archive" -OutFile $file
if ((Get-FileHash -LiteralPath $file -Algorithm SHA256).Hash -ne $sha256) {
    throw "Checksum mismatch for $archive"
}
tar -xzf $file -C $destination
if ($LASTEXITCODE) { throw "Cannot extract $archive" }
$destination
