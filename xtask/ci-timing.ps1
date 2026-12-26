# SPDX-License-Identifier: Apache-2.0
param(
    [Parameter(Mandatory)][long]$RunId,
    [ValidateSet('warm','cold')][string]$Cache = 'warm'
)
$ErrorActionPreference = 'Stop'

function Get-RunData([string]$path) {
    $json = gh api "repos/{owner}/{repo}/actions/runs/$path" --paginate --slurp
    if ($LASTEXITCODE) { throw "Cannot read Actions run $RunId" }
    $json | ConvertFrom-Json
}

$run = Get-RunData $RunId
$live = $env:GITHUB_RUN_ID -eq "$RunId" -and $run.status -eq 'in_progress'
if ($run.path -ne '.github/workflows/ci.yml' -or (!$live -and $run.status -ne 'completed')) {
    throw 'Select the current CI run or a completed CI run.'
}
$start = if ($run.run_attempt -gt 1) { $run.run_started_at } else { $run.created_at }
$limit = if ($Cache -eq 'cold') { 420 } elseif ($run.head_branch -eq 'main' -and $run.event -ne 'pull_request') { 180 } else { 120 }
$pages = Get-RunData "$RunId/attempts/$($run.run_attempt)/jobs?per_page=100"
$jobs = @($pages.jobs | Where-Object { $_.conclusion -ne 'skipped' -and $_.started_at -and $_.completed_at })
$rows = foreach ($job in $jobs) {
    $setup = $job.steps | Where-Object { $_.name -like '*setup-windows-rust*' -and $_.conclusion -ne 'skipped' }
    [pscustomobject]@{
        Job = $job.name
        Queue = [int]($job.started_at - $job.created_at).TotalSeconds
        Setup = if ($setup) { [int]($setup.completed_at - $setup.started_at).TotalSeconds }
        Run = [int]($job.completed_at - $job.started_at).TotalSeconds
        Finish = [int]($job.completed_at - $start).TotalSeconds
        Result = $job.conclusion
    }
}
$peak = ($jobs | ForEach-Object {
    $time = $_.started_at
    $jobs.Where({ $_.started_at -le $time -and $_.completed_at -gt $time }).Count
} | Measure-Object -Maximum).Maximum
$total = ($rows | Measure-Object Run -Sum).Sum
$windows = ($jobs | Where-Object { $_.labels -like 'windows-*' } | ForEach-Object {
    ($_.completed_at - $_.started_at).TotalSeconds
} | Measure-Object -Sum).Sum
$table = $rows | Sort-Object Finish -Descending | Format-Table -AutoSize | Out-String -Width 160
$end = if ($live) { [datetime]::UtcNow } else { $run.updated_at }
$wall = [Math]::Ceiling(($end - $start).TotalSeconds)
$report = @(
    "CI #$($run.run_number) attempt $($run.run_attempt) $($run.head_sha) $Cache"
    "Wall $wall/$limit s | Windows $windows s | Job time $total s | Peak concurrency $peak | $($jobs.Count) completed jobs"
    $table
)
$report
if ($live) {
    @('~~~') + $report + '~~~' | Add-Content -LiteralPath $env:GITHUB_STEP_SUMMARY
}
if ($wall -gt $limit -or (!$live -and $run.conclusion -ne 'success')) { exit 1 }
exit 0
