# SPDX-License-Identifier: Apache-2.0
$ErrorActionPreference = 'Stop'
$tar = Join-Path $env:ProgramFiles 'Git/usr/bin/tar.exe'
$sw = [Diagnostics.Stopwatch]::StartNew()
& $tar --posix -cf cache.tzst -P -C $env:RUNNER_TEMP --force-local --use-compress-program 'zstd -T0' forge-store cargo/registry/cache cargo/registry/index
if ($LASTEXITCODE) { throw 'tar' }
"Cold archive $($sw.Elapsed.TotalSeconds) seconds, $((Get-Item cache.tzst).Length) bytes"
