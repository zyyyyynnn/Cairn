# SPDX-License-Identifier: Apache-2.0
[CmdletBinding()]
param(
    [Parameter(Mandatory, ParameterSetName='Restore')][string]$Lineage,
    [Parameter(Mandatory, ParameterSetName='Restore')][string]$Primary,
    [Parameter(ParameterSetName='Restore')][string]$Matched,
    [Parameter(Mandatory, ParameterSetName='Publish')][string]$Snapshot
)
$ErrorActionPreference = 'Stop'
$forge = Join-Path $env:FORGE_HOME 'bin/forge.exe'

function Get-ForgeInventory {
    $status = & $forge store status
    if ($LASTEXITCODE) { throw "forge store status exited with $LASTEXITCODE" }
    $units = $status | Select-String '^compiled units\s+([0-9]+)\b'
    if (!$units) { throw 'Missing compiled unit count in Forge store status' }
    $archives = [IO.Directory]::GetFiles((Join-Path $env:CARGO_HOME 'registry/cache'), '*.crate', 'AllDirectories')
    "$($units.Matches[0].Groups[1].Value) units, $($archives.Length) archives"
}

if ($PSCmdlet.ParameterSetName -eq 'Restore') {
    $policy = @{
        'dev-ui-tools' = @{ limit = '500M' }
        'dev-ui-headless' = @{ limit = '3900M'; scope = 'host' }
        'dev-ui-windows' = @{ limit = '3900M'; scope = 'host' }
        'dev-bytecode' = @{ limit = '2500M' }
        'dev-desktop' = @{ limit = '1800M' }
        'dev-engine' = @{ limit = '1500M' }
        'quality-desktop' = @{ limit = '1500M' }
        'quality-engine' = @{ limit = '1000M' }
        'release-desktop' = @{ limit = '2200M' }
        'release-engine' = @{ limit = '1100M' }
    }[$Lineage]
    if (!$policy) { throw "Unknown Forge cache lineage $Lineage" }
    $prefix = $Primary -replace '-main$', '-'
    $plan = @{ prefix = $prefix; limit = $policy.limit }
    if ($Matched -and $Matched.StartsWith($prefix)) {
        $plan.inventory = Get-ForgeInventory
    }
    if ($policy.scope -eq 'host') {
        $plan.started = [DateTimeOffset]::UtcNow.ToUnixTimeSeconds()
    }
    $plan | ConvertTo-Json -Compress
    return
}

$plan = $Snapshot | ConvertFrom-Json
$unchanged = $plan.inventory -and $plan.inventory -eq (Get-ForgeInventory)
if ($unchanged -and !$plan.started) { return }

$options = @('--max-size', $plan.limit, '--lock-timeout', '15')
if ($plan.started) {
    # Forge refreshes manifest timestamps on hits. Only a complete host build visits its entire graph.
    $elapsed = [DateTimeOffset]::UtcNow.ToUnixTimeSeconds() - $plan.started
    $hours = [TimeSpan]::FromSeconds($elapsed + 1).TotalHours.ToString('R', [cultureinfo]::InvariantCulture)
    $options += '--older-than', "${hours}h"
}
& $forge store gc @options | Out-Host
if ($LASTEXITCODE) { throw "forge store gc exited with $LASTEXITCODE" }
if ($unchanged -and $plan.inventory -eq (Get-ForgeInventory)) { return }
$plan.prefix
