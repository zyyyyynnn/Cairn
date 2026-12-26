# SPDX-License-Identifier: Apache-2.0
$ErrorActionPreference = 'Stop'

$status = & (Join-Path $env:FORGE_HOME 'bin/forge.exe') store status
if ($LASTEXITCODE) { throw "forge store status exited with $LASTEXITCODE" }
$units = $status | Select-String '^compiled units\s+([0-9]+)\b'
if (!$units) { throw 'Missing compiled unit count in Forge store status' }

$archives = [IO.Directory]::GetFiles((Join-Path $env:CARGO_HOME 'registry/cache'), '*.crate', 'AllDirectories')
"$($units.Matches[0].Groups[1].Value) units, $($archives.Length) archives"
