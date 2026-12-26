# SPDX-License-Identifier: Apache-2.0
param(
    [string]$Reports = (Join-Path (Split-Path -Parent $PSScriptRoot) 'target/reports'),
    [ValidateSet('engine', 'desktop')][string[]]$Suites = @('engine', 'desktop')
)
$ErrorActionPreference = 'Stop'
foreach ($suite in $Suites) {
    $reference = Get-Content -Raw -LiteralPath (Join-Path $Reports "$suite.json") | ConvertFrom-Json -AsHashtable
    $expected = @(foreach ($binary in $reference['rust-suites'].Values) {
        foreach ($name in $binary.testcases.Keys) { "$($binary['binary-id']) $name" }
    })
    [xml]$report = Get-Content -Raw -LiteralPath (Join-Path $Reports "$suite.xml")
    $actual = @(foreach ($binary in $report.testsuites.testsuite) {
        foreach ($case in $binary.testcase) { "$($binary.name) $($case.name)" }
    })
    if (!$expected.Count -or !$actual.Count -or $actual.Count -ne [int]$report.testsuites.tests) {
        throw "$suite has an empty or incomplete test inventory"
    }
    $delta = Compare-Object $expected $actual -CaseSensitive
    if ($delta) { throw "Test identities differ in $suite. $($delta | Out-String)" }
    foreach ($group in $report.testsuites.testsuite | Group-Object { ($_.name -split '::')[0] }) {
        $count = ($group.Group | Measure-Object -Property tests -Sum).Sum
        $line = "$($group.Name) matched $count tests"
        Write-Host $line
        if ($env:GITHUB_STEP_SUMMARY) { Add-Content -LiteralPath $env:GITHUB_STEP_SUMMARY -Value "- $line" }
    }
}
