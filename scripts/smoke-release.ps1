# SPDX-License-Identifier: Apache-2.0
param([Parameter(Mandatory)][string]$BinDir, [string]$Dist = "dist")
$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $true
$manifest = Get-Content -Raw Cargo.toml
if ($manifest -notmatch '(?m)^version = "(\d+\.\d+\.\d+)"') { throw 'Missing product version' }
$version = $Matches[1]
$names = 'Cairn','CairnCli','CairnService','CairnWorker','CairnSetup','CairnInstallGuard','CairnUninstall'
foreach ($name in $names) {
    $file = Get-Item -LiteralPath (Join-Path $BinDir "$name.exe")
    if ($file.VersionInfo.FileVersion -ne $version) { throw "Unexpected $name version $($file.VersionInfo.FileVersion)" }
    $reader = [IO.BinaryReader]::new($file.OpenRead())
    try {
        if ($reader.ReadUInt16() -ne 0x5A4D) { throw "$name has no DOS header" }
        $reader.BaseStream.Position = 60
        $reader.BaseStream.Position = $reader.ReadUInt32()
        if ($reader.ReadUInt32() -ne 0x4550 -or $reader.ReadUInt16() -ne 0x8664) { throw "$name is not x64 PE" }
    } finally { $reader.Dispose() }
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
if ($env:CAIRN_SIGNING -eq 'required') {
    foreach ($file in @($msi, (Join-Path $Dist 'CairnSetup.exe'))) {
        $sig = Get-AuthenticodeSignature -LiteralPath $file
        if ($sig.Status -ne 'Valid') { throw "Signature status for $file is $($sig.Status)" }
        if ($env:CAIRN_SIGN_SUBJECT_CONTAINS -and $sig.SignerCertificate.Subject -notlike "*$env:CAIRN_SIGN_SUBJECT_CONTAINS*") { throw "Signer for $file does not match" }
    }
}
Write-Host "Verified seven x64 version resources, CLI, Worker extraction and MSI contents for $version."
