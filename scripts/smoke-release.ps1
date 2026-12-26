# SPDX-License-Identifier: Apache-2.0
param([Parameter(Mandatory)][string]$BinDir, [string]$Dist = "dist")
$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $true
$version = (Get-Content -Raw desktop/nsh.json | ConvertFrom-Json).version
if ($version -notmatch '^\d+\.\d+\.\d+$') { throw 'Missing product version' }
$numeric = [version]"$version.0"
$names = 'Cairn','CairnCli','CairnService','CairnWorker','CairnSetup','CairnInstallGuard','CairnUninstall'
foreach ($name in $names) {
    $file = Get-Item -LiteralPath (Join-Path $BinDir "$name.exe")
    $info = $file.VersionInfo
    if ($info.FileVersion -ne $version -or $info.ProductVersion -ne $version -or
        $info.FileVersionRaw -ne $numeric -or $info.ProductVersionRaw -ne $numeric) {
        throw "Unexpected $name versions: file $($info.FileVersion) / $($info.FileVersionRaw), product $($info.ProductVersion) / $($info.ProductVersionRaw), expected $version"
    }
    $reader = [System.Reflection.PortableExecutable.PEReader]::new($file.OpenRead())
    try {
        if ($reader.PEHeaders.CoffHeader.Machine -ne 'Amd64') { throw "$name is not x64 PE" }
        $symbols = @($reader.ReadDebugDirectory() | Where-Object Type -eq CodeView)
        if ($symbols.Count -ne 1 -or $reader.ReadCodeViewDebugDirectoryData($symbols[0]).Path -cne "$name.pdb") {
            throw "Expected a portable reference to $name.pdb"
        }
    } finally {
        $reader.Dispose()
    }
}
& (Join-Path $BinDir 'CairnCli.exe') --help | Out-Null
$staging = New-TemporaryFile
$report = "$($staging.FullName).jsonl"
try {
    @{ source_id=1; record_key=1; modified_ts=1; path=(Resolve-Path assets/icons/cairn-64.png).Path } |
        ConvertTo-Json -Compress | Set-Content -LiteralPath $staging.FullName
    & (Join-Path $BinDir 'CairnWorker.exe') --extract-properties --batch $staging.FullName --out $report
    $row = Get-Content -Raw -LiteralPath $report | ConvertFrom-Json
    if ($row.extraction.outcome -ne 'found' -or ($row.extraction.properties.dimensions -join 'x') -ne '64x64') {
        throw 'Worker failed PNG extraction'
    }
} finally {
    Remove-Item -LiteralPath $staging.FullName
    if (Test-Path -LiteralPath $report) { Remove-Item -LiteralPath $report }
}
$msi = (Resolve-Path (Join-Path $Dist 'cairn.msi')).Path
$installer = New-Object -ComObject WindowsInstaller.Installer
$database = $installer.OpenDatabase($msi, 0)
$view = $database.OpenView("SELECT ``Value`` FROM ``Property`` WHERE ``Property``='ProductVersion'")
$view.Execute()
$packageVersion = $view.Fetch().StringData(1)
$view.Close()
if ($packageVersion -ne $version) { throw "Unexpected MSI version $packageVersion, expected $version" }
$unpack = [IO.Directory]::CreateTempSubdirectory('cairn-msi-').FullName
try {
    $install = Start-Process msiexec.exe -WindowStyle Hidden -Wait -PassThru -ArgumentList "/a `"$msi`" /qn TARGETDIR=`"$unpack`""
    if ($install.ExitCode) { throw "MSI extraction failed: $($install.ExitCode)" }
    foreach ($name in $names) {
        if ($name -notin 'CairnInstallGuard','CairnSetup' -and !(Get-ChildItem $unpack -Recurse -Filter "$name.exe")) {
            throw "Missing MSI payload: $name"
        }
    }
} finally {
    Remove-Item -LiteralPath $unpack -Recurse -Force
}
if ((Get-Item -LiteralPath (Join-Path $Dist 'CairnSetup.exe')).VersionInfo.FileVersion -ne $version) { throw 'Unexpected setup bootstrapper version' }
Write-Host "Verified seven x64 version resources, CLI, Worker extraction and MSI contents for $version."
