# SPDX-License-Identifier: Apache-2.0
[CmdletBinding()]
param(
    [Parameter(Mandatory, ParameterSetName='Bootstrap')][string]$Bootstrap,
    [Parameter(Mandatory, ParameterSetName='Task')][string]$Task
)

$start = [Diagnostics.ProcessStartInfo]::new(($Bootstrap ? $Bootstrap : $Task))
[void]$start.Environment.Remove('FORGE_CODEGEN_THREADS')
if ($PSCmdlet.ParameterSetName -eq 'Bootstrap') {
    [void]$start.Environment.Remove('CAIRN_ARTIFACT_TOKEN')
}
if ($Bootstrap -or $env:CAIRN_COLD_RUN -eq 'true') {
    foreach ($name in @($start.Environment.Keys) -like 'FORGE_STORE_S3_*') {
        [void]$start.Environment.Remove($name)
    }
    return $start
}

$start.Environment['FORGE_STORE_S3_PREFIX'] = 'forge'
$start.Environment['FORGE_STORE_S3_REGION'] = 'auto'
$cores = [Environment]::ProcessorCount
# Forge holds a worker through each synchronous S3 transfer.
if ($env:FORGE_STORE_S3_BUCKET -and $cores -lt 8 -and
    !$env:FORGE_JOBS -and !$env:CARGO_BUILD_JOBS -and !$env:FORGE_POWER) {
    $start.Environment['FORGE_JOBS'] = [string][Math]::Min(8, 2 * $cores)
}
$start
