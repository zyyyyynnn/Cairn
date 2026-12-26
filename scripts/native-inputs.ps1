param([string]$Trace, [string]$Log, [string]$Target)
$ErrorActionPreference = 'Stop'
$failures = @(foreach ($line in [IO.File]::ReadLines($Log)) {
    $fields = $line.Split([char]9)
    if ($fields[0] -eq 'unit' -and $fields[8] -eq 'untracked build input') { $fields[1] }
})
Write-Host "[DEBUG-native] rejected $($failures -join ',')"
$dirs = @{}
foreach ($file in Get-ChildItem -LiteralPath $Trace -File) {
    $crate = $file.Name.Split('-')[0]
    $key = [IO.File]::ReadAllLines($file.FullName)
    $i = [array]::IndexOf($key, 'search')
    if ($i -lt 0) { continue }
    for ($j = $i + 1; $j -lt $key.Length -and $key[$j] -ne 'env'; $j++) {
        if ($key[$j] -ne 'native') { continue }
        $native = $key[$j+1]
        $hash = $key[$j+2] -match '^[0-9a-f]{64}$'
        $dir = $native.Replace('$TARGET', $Target)
        $tag = if ($native -match '(?:\\|/)build[\\/](?<name>[\w-]+)') { $Matches.name } else { 'external' }
        $internal = $native.StartsWith('$TARGET')
        $dirs["$tag $hash $internal"] = $dir
        if ($failures -contains $crate) { Write-Host "[DEBUG-native] $crate dir=$tag tracked=$hash internal=$internal" }
    }
}
foreach ($item in $dirs.GetEnumerator()) {
    $dir = $item.Value
    if (!(Test-Path -LiteralPath $dir -PathType Container)) { Write-Host "[DEBUG-native] $($item.Key) absent"; continue }
    $entries = @(Get-ChildItem -Force -LiteralPath $dir -Recurse)
    $kinds = $entries | Group-Object Extension | ForEach-Object { "$($_.Name)=$($_.Count)" }
    Write-Host "[DEBUG-native] $($item.Key) $kinds"
    foreach ($entry in $entries) {
        if ($entry.PSIsContainer) { continue }
        try {
            $handle = [IO.File]::OpenRead($entry.FullName)
            if ($entry.Extension -in '.a','.lib') {
                $buf = [byte[]]::new(8)
                [void]$handle.Read($buf,0,8)
                $kind = [Text.Encoding]::ASCII.GetString($buf)
                Write-Host "[DEBUG-native] $($entry.Name) ar=$($kind.StartsWith('!<arch>')) thin=$($kind.StartsWith('!<thin>'))"
            }
            $handle.Dispose()
        } catch { Write-Host "[DEBUG-native] unreadable $($entry.Extension) $($_.Exception.GetType().Name)" }
    }
}
