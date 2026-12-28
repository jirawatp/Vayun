# Negative cases use an isolated miniature checkout and no native binaries.
# Optional -SourceName native-runtime-07 also audits an existing package in place.
[CmdletBinding()]
param([string]$SourceName)
$ErrorActionPreference = 'Stop'
if ($env:OS -ne 'Windows_NT' -or ![Environment]::Is64BitProcess) { throw 'Requires x64 Windows.' }
$Scripts = Split-Path -Parent $PSScriptRoot
$ToolName = 'stage-windows-native-deps.ps1'
$Tool = Join-Path $Scripts $ToolName
if ($SourceName) { & $Tool -SourceName $SourceName -AuditOnly }

function Assert-VayunStageFailure([hashtable]$Options, [string]$Expected) {
    try {
        & $Tool @Options
    } catch {
        if ($_.Exception.Message -cne $Expected) { throw }
        return
    }
    throw 'Unexpectedly accepted invalid staging inputs.'
}

$Usage = 'Give a native-runtime source and a fresh native-deps name, or one name with -AuditOnly.'
foreach ($Bad in '../native-runtime', 'native-runtime-02/..', 'native-runtime-01:*', 'NATIVE-RUNTIME',
    "native-runtime-01$([char]10)", 'native-runtime-1234567', 'native-runtime-work') {
    Assert-VayunStageFailure @{ SourceName = $Bad; AuditOnly = $true } $Usage
}
foreach ($Bad in '../out', 'native-deps', 'native-deps-old', 'native-deps-0\test', 'native-deps-1:stream', 'native-deps-?') {
    Assert-VayunStageFailure @{ SourceName = 'native-runtime'; Name = $Bad } $Usage
}
Assert-VayunStageFailure @{ SourceName = 'native-runtime' } $Usage
Assert-VayunStageFailure @{ SourceName = 'native-runtime'; Name = 'native-deps-01'; AuditOnly = $true } $Usage

$Build = Join-Path (Split-Path -Parent $Scripts) 'build'
$At = [IO.Path]::GetPathRoot($Build)
if ($At -notmatch '\A[A-Za-z]:\\\z' -or [IO.DriveInfo]::new($At).DriveType -ne [IO.DriveType]::Fixed) {
    throw 'Test requires a local fixed drive.'
}
foreach ($Part in $Build.Substring($At.Length).Split('\')) {
    $At = Join-Path $At $Part
    if ([int][IO.File]::GetAttributes($At) -band 0x441400) { throw 'Unexpected test path.' }
}
$Work = Join-Path $Build "native-deps-test-$([Guid]::NewGuid().ToString('N'))"
New-Item -ItemType Directory -Path $Work | Out-Null
$TestScripts = Join-Path $Work 'scripts'
$TestBuild = Join-Path $Work 'build'
$Package = Join-Path $TestBuild 'native-runtime'
$Bridge = Join-Path $Package 'bridge'
$Old = Join-Path $TestBuild 'native-deps-02'
$Junction = Join-Path $TestBuild 'native-runtime-03'
$Dirs = @($TestScripts, $TestBuild, $Package, $Bridge, $Old)
foreach ($Folder in 'windows-driver', 'windows-driver/os_adapter', 'windows-driver/os_adapter/windows',
    'windows-driver/os_adapter/windows/.build', 'windows-speech', 'windows-speech/lib') {
    $Dirs += Join-Path $Bridge $Folder
}
$Tool = Join-Path $TestScripts $ToolName
$Ref = Join-Path $TestScripts 'computer-use.ref'
$Header = Join-Path $Bridge 'windows-driver/backend.json'
$Other = Join-Path $Bridge 'windows-speech/lib/extra.txt'
$Marker = Join-Path $Old 'untouched.txt'
$Stage = @{ SourceName = 'native-runtime'; Name = 'native-deps-01' }
try {
    foreach ($Dir in $Dirs) { New-Item -ItemType Directory -Path $Dir | Out-Null }
    [IO.File]::Copy((Join-Path $Scripts $ToolName), $Tool)
    [IO.File]::WriteAllText($Ref, 'ref=unreviewed')
    Assert-VayunStageFailure $Stage 'Review the updated computer-use revision before staging native dependencies.'
    [IO.File]::WriteAllText($Ref, 'ref=a42ba925ad758566959737faf4af3d5f4f3e957c')
    [IO.File]::WriteAllText($Marker, 'keep')
    Assert-VayunStageFailure @{ SourceName = 'native-runtime'; Name = 'native-deps-02' } 'Choose a fresh dependency name.'
    Assert-VayunStageFailure @{ Name = 'native-deps-02'; AuditOnly = $true } 'Unexpected native dependency entry.'
    [IO.File]::WriteAllText($Other, 'extra')
    Assert-VayunStageFailure $Stage 'Unexpected native dependency entry.'
    Remove-Item -LiteralPath $Other
    [IO.File]::WriteAllText($Header, '{}')
    Assert-VayunStageFailure $Stage 'Unexpected native dependency size.'
    [IO.File]::WriteAllBytes($Header, [byte[]]::new(631))
    Assert-VayunStageFailure $Stage 'Unrecognized native dependency hash.'
    Remove-Item -LiteralPath $Header
    New-Item -ItemType HardLink -Path $Header -Target $Marker | Out-Null
    Assert-VayunStageFailure $Stage 'Linked dependency file.'
    New-Item -ItemType Junction -Path $Junction -Target $Package | Out-Null
    Assert-VayunStageFailure @{ SourceName = 'native-runtime-03'; AuditOnly = $true } 'Redirected or offline dependency entry.'
    if ([IO.Directory]::GetFileSystemEntries($TestBuild, 'native-deps-01*').Length -or
        [IO.File]::ReadAllText($Marker) -cne 'keep') { throw 'A rejected request changed the staging tree.' }
} finally {
    # Remove only these generated entries, never traverse links or delete a tree.
    if ([IO.Directory]::Exists($Junction)) { [IO.Directory]::Delete($Junction, $false) }
    foreach ($File in $Header, $Marker, $Other, $Ref, $Tool) { [IO.File]::Delete($File) }
    [array]::Reverse($Dirs)
    foreach ($Dir in $Dirs) {
        if ([IO.Directory]::Exists($Dir)) { [IO.Directory]::Delete($Dir, $false) }
    }
    [IO.Directory]::Delete($Work, $false)
}
Write-Output 'Windows native dependency staging checks passed.'
