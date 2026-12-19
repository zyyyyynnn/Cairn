# SPDX-License-Identifier: Apache-2.0
param(
    [string]$ToolsDir = (Join-Path (Split-Path -Parent $PSScriptRoot) 'target/tools/xtask')
)
$ErrorActionPreference = 'Stop'
$source = Join-Path (Split-Path -Parent $PSScriptRoot) 'tools/xtask/CairnXtask.exe'
$sha256 = '2e6fc17a9e6eac7da13e126a85877b3c3abb9ee962c71c30b6b14f4936d80031'
if (-not (Test-Path -LiteralPath $source)) {
    throw "Missing prebuilt xtask executable at $source"
}
$actual = (Get-FileHash -LiteralPath $source -Algorithm SHA256).Hash.ToLowerInvariant()
if ($actual -ne $sha256) {
    throw "Checksum mismatch for $source (expected $sha256, got $actual)"
}
New-Item -ItemType Directory -Path $ToolsDir -Force | Out-Null
$target = Join-Path $ToolsDir 'CairnXtask.exe'
Copy-Item -LiteralPath $source -Destination $target -Force
$target
