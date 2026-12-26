# SPDX-License-Identifier: Apache-2.0
param([Parameter(Mandatory)][string]$ToolsDir)
$ErrorActionPreference = 'Stop'
$version = '7.0.1'
$bin = Join-Path $ToolsDir 'wix'
dotnet tool install wix --tool-path $bin --version $version | Out-Host
if ($LASTEXITCODE) { throw "WiX $version installation failed" }
$exe = Join-Path $bin 'wix.exe'
$reported = & $exe --version
if ($LASTEXITCODE -or ($reported -split '\+')[0] -cne $version) { throw "Expected WiX $version" }
& $exe extension add -g "WixToolset.Util.wixext/$version" -acceptEula wix7 | Out-Host
if ($LASTEXITCODE) { throw "WiX Util $version installation failed" }
$bin
