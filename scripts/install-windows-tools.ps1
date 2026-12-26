# SPDX-License-Identifier: Apache-2.0
param(
    [Parameter(Mandatory)][string]$ToolsDir,
    [switch]$Nsh,
    [switch]$Inventory,
    [switch]$Wix,
    [switch]$WorkflowLint
)
$ErrorActionPreference = 'Stop'

$assets = @(
    if ($Nsh) {
        @{
            Name = 'nsh'
            Url = 'https://github.com/longbridge/nsh/releases/download/v0.10.1/nsh-windows-x86_64.zip'
            Digest = '85f8fd4be215834b92863a0fe882bab6fd4a35873017730331e6d3f253d0b896'
        }
    }
    if ($Inventory) {
        @{
            Name = 'nextest'
            Url = 'https://github.com/nextest-rs/nextest/releases/download/cargo-nextest-0.9.152/cargo-nextest-0.9.152-x86_64-pc-windows-msvc.zip'
            Digest = 'cc6bf4b6a7ac18e462cd6c9bae67e26921b888249c2988c6acabf3df387ed9d6'
        }
    }
    if ($WorkflowLint) {
        @{
            Name = 'zizmor'
            Url = 'https://github.com/zizmorcore/zizmor/releases/download/v1.33.1/zizmor-x86_64-pc-windows-msvc.zip'
            Digest = 'f02ebeedf651da468b4de19d31f0609050af74e11be41dc46d82e355cf44f68b'
        }
        @{
            Name = 'actionlint'
            Url = 'https://github.com/rhysd/actionlint/releases/download/v1.7.12/actionlint_1.7.12_windows_amd64.zip'
            Digest = '6e7241b51e6817ea6a047693d8e6fed13b31819c9a0dd6c5a726e1592d22f6e9'
        }
    }
)

New-Item -ItemType Directory -Path $ToolsDir -Force | Out-Null
$installForge = Join-Path $PSScriptRoot 'install-forge.ps1'
$jobs = @(
    Start-ThreadJob -ArgumentList $installForge,$ToolsDir -ScriptBlock {
        param($script, $root)
        $ErrorActionPreference = 'Stop'
        $homeDir = & $script -ToolsDir (Join-Path $root 'forge-tools')
        @{ ForgeHome = $homeDir; Bin = Join-Path $homeDir 'bin' }
    }
    if ($Wix) {
        $installer = Join-Path $PSScriptRoot 'install-wix.ps1'
        Start-ThreadJob -ArgumentList $installer,$ToolsDir -ScriptBlock {
            param($script, $root)
            $ErrorActionPreference = 'Stop'
            @{ Bin = & $script -ToolsDir $root }
        }
    }
    foreach ($asset in $assets) {
        Start-ThreadJob -ArgumentList $asset,$ToolsDir -ScriptBlock {
            param($asset, $root)
            $ErrorActionPreference = 'Stop'
            $dir = if ($asset.Name -eq 'nsh') { $root } else { Join-Path $root $asset.Name }
            $archive = Join-Path $root "$($asset.Name).zip"
            Invoke-WebRequest $asset.Url -OutFile $archive
            if ((Get-FileHash -LiteralPath $archive).Hash -ne $asset.Digest) {
                throw "$($asset.Name) release checksum mismatch"
            }
            [IO.Compression.ZipFile]::ExtractToDirectory($archive, $dir, $true)
            Remove-Item -LiteralPath $archive
            @{ Bin = if ($asset.Name -eq 'nsh') { Join-Path $root 'nsh/bin' } else { $dir } }
        }
    }
)
$installed = $jobs | Receive-Job -Wait -AutoRemoveJob -ErrorAction Stop
[pscustomobject]@{
    ForgeHome = ($installed | Where-Object { $_.ForgeHome }).ForgeHome
    Bin = $installed.Bin
}
