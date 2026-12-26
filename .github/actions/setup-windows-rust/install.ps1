# SPDX-License-Identifier: Apache-2.0
$ErrorActionPreference = 'Stop'
$result = Join-Path $env:RUNNER_TEMP "tools-$PID.json"
try {
    $options = @{
        ToolsDir = $env:RUNNER_TEMP
        Nsh = $env:INSTALL_NSH -eq 'true'
        Wix = $env:INSTALL_WIX -eq 'true'
        Inventory = $env:INSTALL_INVENTORY -eq 'true'
        WorkflowLint = $env:INSTALL_WORKFLOW_LINT -eq 'true'
    }
    $runner = Start-ThreadJob {
        $ErrorActionPreference = 'Stop'
        $paths = @($env:GITHUB_WORKSPACE, $env:RUNNER_TEMP, $env:TEMP, $env:RUSTUP_HOME)
        Add-MpPreference -ExclusionPath ($paths | Where-Object { $_ } | Sort-Object -Unique)
    }
    $rust = Start-ThreadJob -ArgumentList $env:GITHUB_WORKSPACE -ScriptBlock {
        param($workspace)
        $ErrorActionPreference = 'Stop'
        & "$workspace/xtask/rust-toolchain.ps1"
    }
    $tools = & "$env:GITHUB_WORKSPACE/scripts/install-windows-tools.ps1" @options
    $runner | Receive-Job -Wait -AutoRemoveJob -ErrorAction Stop
    $channel = $rust | Receive-Job -Wait -AutoRemoveJob -ErrorAction Stop
    @{
        Channel = $channel
        RustupHome = $env:RUSTUP_HOME
        ForgeHome = $tools.ForgeHome
        Bin = $tools.Bin
        Archiver = $env:AR_x86_64_pc_windows_msvc
        Flags = $env:ARFLAGS_x86_64_pc_windows_msvc
    } | ConvertTo-Json -Compress | Set-Content -LiteralPath $result
} catch {
    @{ Error = $_.ToString() } | ConvertTo-Json -Compress | Set-Content -LiteralPath $result
    exit 1
}
