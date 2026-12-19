# SPDX-License-Identifier: Apache-2.0
param(
    [string]$ToolsDir = (Join-Path (Split-Path -Parent $PSScriptRoot) 'target/tools/xtask')
)
$ErrorActionPreference = 'Stop'
$source = Join-Path (Split-Path -Parent $PSScriptRoot) 'tools/xtask/CairnXtask.exe'
$sha256 = 'aeb41693f51b1cff6bb403e2b51318a57ed5a95fa98ec05611504d45528ae55d'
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
