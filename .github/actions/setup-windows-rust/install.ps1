# SPDX-License-Identifier: Apache-2.0
$ErrorActionPreference = 'Stop'
$install = @{
    ToolsDir = $env:RUNNER_TEMP
    Nsh = $env:INSTALL_NSH -eq 'true'
    Wix = $env:INSTALL_WIX -eq 'true'
    Inventory = $env:INSTALL_INVENTORY -eq 'true'
    WorkflowLint = $env:INSTALL_WORKFLOW_LINT -eq 'true'
}
$tools = try {
    & "$env:GITHUB_WORKSPACE/scripts/install-windows-tools.ps1" @install
} catch {
    @{ Error = $_.ToString() }
}
$tools | Export-Clixml -LiteralPath "$env:RUNNER_TEMP/windows-tools.xml"
