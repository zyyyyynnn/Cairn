# SPDX-License-Identifier: Apache-2.0
param(
    [string]$ToolsDir = (Join-Path (Split-Path -Parent $PSScriptRoot) 'target/tools/xtask')
)
$ErrorActionPreference = 'Stop'
$source = Join-Path (Split-Path -Parent $PSScriptRoot) 'tools/xtask/CairnXtask.exe'
$sha256 = '07a2e24837a785761e59838ef86354981ff949ff90b2301f80f85c51256393fc'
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
