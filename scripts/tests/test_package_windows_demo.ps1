# Inert PE headers and a synthetic licence writer only. No process is started.
$ErrorActionPreference = 'Stop'
. (Join-Path (Split-Path -Parent $PSScriptRoot) 'package-windows-demo.ps1')

function New-VayunDemoImage([string]$Tag = 'VAYUN_PORTABLE_RUST_DEMO_V1', [int]$Offset = 512) {
    $Image = [byte[]]::new(1024)
    $Image[0] = 77
    $Image[1] = 90
    $Image[60] = 128
    $Image[128] = 80
    $Image[129] = 69
    $Image[132] = 0x64
    $Image[133] = 0x86
    $Image[134] = 1
    $Image[148] = 240
    $Image[150] = 0x22
    $Image[152] = 0x0B
    $Image[153] = 2
    [BitConverter]::GetBytes(8192).CopyTo($Image, 208)
    [BitConverter]::GetBytes(512).CopyTo($Image, 212)
    # One section. Only the first 256 of 512 bytes are mapped.
    [BitConverter]::GetBytes(256).CopyTo($Image, 400)
    [BitConverter]::GetBytes(4096).CopyTo($Image, 404)
    [BitConverter]::GetBytes(512).CopyTo($Image, 408)
    [BitConverter]::GetBytes(512).CopyTo($Image, 412)
    [BitConverter]::GetBytes(0x40000040).CopyTo($Image, 428)
    [Text.Encoding]::ASCII.GetBytes($Tag).CopyTo($Image, $Offset)
    return ,$Image
}

function Assert-VayunNoDemoTag([byte[]]$Bytes) {
    if (Test-VayunDemoMarker $Bytes) { throw 'Accepted an invalid Windows Demo marker.' }
}

$Tag = 'VAYUN_PORTABLE_RUST_DEMO_V1'
$Valid = New-VayunDemoImage
if (!(Test-VayunDemoMarker $Valid)) { throw 'Missing tag in mapped read-only data.' }
Assert-VayunNoDemoTag ([byte[]]::new(0))
Assert-VayunNoDemoTag ($Valid[0..599])
Assert-VayunNoDemoTag (New-VayunDemoImage ($Tag + '0'))
Assert-VayunNoDemoTag (New-VayunDemoImage ($Tag.ToLowerInvariant()))
Assert-VayunNoDemoTag (New-VayunDemoImage $Tag 768)
Assert-VayunNoDemoTag ((New-VayunDemoImage 'ordinary') + [Text.Encoding]::ASCII.GetBytes($Tag))
# Wrong machine, section count, header, DLL, image bounds, section bounds or permissions.
foreach ($Change in @(@(132, 76), @(134, 0), @(134, 97), @(148, 111), @(151, 32),
                      @(152, 12), @(209, 8), @(213, 1), @(407, 255), @(415, 255),
                      @(428, 0), @(431, 192), @(431, 96))) {
    $Bad = $Valid.Clone()
    $Bad[$Change[0]] = $Change[1]
    Assert-VayunNoDemoTag $Bad
}

function Write-VayunNativeNotices([string]$Root, [string]$OutFile) {
    $script:NoticeCalls++
    $Folder = [IO.Path]::GetDirectoryName($OutFile)
    if ($Root -cne $FixtureRoot -or [IO.Path]::GetDirectoryName($Folder) -cne $FixtureRoot -or
        [IO.Path]::GetFileName($OutFile) -cne 'THIRD_PARTY_LICENSES.txt' -or [IO.Directory]::Exists($Publish)) {
        throw 'Notices were requested outside the unpublished fixture.'
    }
    $Notices = @'
Third-party software in Vayun

Rust crates linked into the app (2)
npm packages bundled into the app's interface (1)
'@
    switch ($script:NoticeMode) {
        'missing' { return }
        'failed' { throw 'Synthetic notice failure.' }
        'empty' { $Notices = '' }
        'wrong' { $Notices += ' Python packages in the agent runtime (1)' }
        'extra' { [IO.Directory]::CreateDirectory((Join-Path $Folder 'bridge')) | Out-Null }
        'race' { [IO.Directory]::CreateDirectory((Join-Path $Publish 'original')) | Out-Null }
    }
    [IO.File]::WriteAllText($OutFile, $Notices)
}

function Assert-VayunPackageFailure([string]$Pattern, [int]$Calls = 0, [switch]$Existing) {
    $script:NoticeCalls = 0
    try {
        New-VayunDemoPackage -Root $FixtureRoot -Destination $Publish | Out-Null
    } catch {
        if ($script:NoticeCalls -ne $Calls -or $_.Exception.Message -cnotmatch $Pattern) { throw }
        if ($script:NoticeMode -eq 'race' -and $Calls -and $_.Exception.GetBaseException() -isnot [IO.IOException]) {
            throw
        }
        if (!$Existing -and [IO.Directory]::Exists($Publish)) { throw 'Published a partial package.' }
        if ([IO.Directory]::GetDirectories($FixtureRoot, '.vayun-demo-*').Length) { throw 'Stage was left behind.' }
        return
    }
    throw 'Packaged an invalid Windows Demo.'
}

$Temp = [IO.Path]::GetFullPath([IO.Path]::GetTempPath()).TrimEnd('\')
$FixtureRoot = [IO.Path]::GetFullPath((Join-Path $Temp ('vayun demo ' + [Guid]::NewGuid().ToString('N'))))
if ([IO.Path]::GetDirectoryName($FixtureRoot) -cne $Temp) { throw 'Invalid Windows Demo fixture path.' }
New-Item -ItemType Directory -Path $FixtureRoot | Out-Null
try {
    $ReleaseFolder = Join-Path $FixtureRoot 'src-tauri/target/release'
    $Dedicated = Join-Path $ReleaseFolder 'vayun-demo.exe'
    $Ordinary = Join-Path $ReleaseFolder 'vayun.exe'
    $Publish = Join-Path $FixtureRoot 'Portable Demo'
    $script:NoticeMode = 'valid'
    [IO.Directory]::CreateDirectory((Join-Path $ReleaseFolder 'bridge/runtime')) | Out-Null
    [IO.File]::WriteAllText((Join-Path $ReleaseFolder 'bridge/runtime/python.exe'), 'old runtime')
    foreach ($File in 'LICENSE','NOTICE') { [IO.File]::WriteAllText((Join-Path $FixtureRoot $File), $File) }
    [IO.File]::WriteAllBytes($Ordinary, $Valid)
    Assert-VayunPackageFailure 'vayun-demo\.exe'
    New-Item -ItemType HardLink -Path $Dedicated -Value $Ordinary | Out-Null
    Assert-VayunPackageFailure 'vayun-demo\.exe'
    Remove-Item -LiteralPath $Dedicated
    [IO.File]::WriteAllText($Ordinary, 'ordinary build')
    [IO.File]::WriteAllBytes($Dedicated, (New-VayunDemoImage 'ordinary'))
    Assert-VayunPackageFailure $Tag
    [IO.File]::WriteAllBytes($Dedicated, ($Valid + [Text.Encoding]::Unicode.GetBytes($HOME)))
    Assert-VayunPackageFailure 'local build path'
    [IO.File]::WriteAllBytes($Dedicated, ($Valid + [Text.Encoding]::ASCII.GetBytes('VAYUN_MCP_PROFILE')))
    Assert-VayunPackageFailure 'profiling binary'
    [IO.File]::WriteAllBytes($Dedicated, $Valid)

    foreach ($Mode in 'missing','empty','extra') {
        $script:NoticeMode = $Mode
        Assert-VayunPackageFailure 'unexpected or incomplete' 1
    }
    $script:NoticeMode = 'wrong'
    Assert-VayunPackageFailure 'Wrong licence' 1
    $script:NoticeMode = 'failed'
    Assert-VayunPackageFailure 'Synthetic notice failure' 1
    $script:NoticeMode = 'race'
    Assert-VayunPackageFailure '.+' 1 -Existing
    Assert-VayunPackageFailure 'unused destination' 0 -Existing
    if (![IO.Directory]::Exists((Join-Path $Publish 'original')) -or
        [IO.Directory]::GetFileSystemEntries($Publish).Length -ne 1) { throw 'Overwrote an existing package.' }

    $Publish = Join-Path $FixtureRoot 'New Demo'
    $script:NoticeMode = 'valid'
    $script:NoticeCalls = 0
    New-VayunDemoPackage -Root $FixtureRoot -Destination $Publish | Out-Null
    $Names = @((Get-ChildItem -LiteralPath $Publish -Force).Name)
    $Expected = 'vayun.exe','Start-Vayun-Demo.cmd','README.txt','LICENSE','NOTICE','THIRD_PARTY_LICENSES.txt'
    if ($script:NoticeCalls -ne 1 -or (Compare-Object $Expected $Names -CaseSensitive)) {
        throw 'Unexpected Demo files or licence calls.'
    }
    foreach ($File in 'LICENSE','NOTICE') {
        if ([IO.File]::ReadAllText((Join-Path $Publish $File)) -cne $File) { throw 'Changed project notice.' }
    }
    $Copy = [IO.File]::ReadAllBytes((Join-Path $Publish 'vayun.exe'))
    if ([BitConverter]::ToString($Copy) -cne [BitConverter]::ToString($Valid)) { throw 'Changed executable.' }
    $Launcher = [IO.File]::ReadAllBytes((Join-Path $Publish 'Start-Vayun-Demo.cmd'))
    $Lines = '@echo off','setlocal DisableDelayedExpansion','start "" /d "%~dp0" "%~dp0vayun.exe"',''
    if ([Text.Encoding]::ASCII.GetString($Launcher) -cne ($Lines -join [Environment]::NewLine)) {
        throw 'Changed Demo launcher.'
    }
    $Readme = [IO.File]::ReadAllBytes((Join-Path $Publish 'README.txt'))
    $Text = [Text.Encoding]::UTF8.GetString($Readme)
    if ([BitConverter]::ToString($Readme, 0, 3) -cne 'EF-BB-BF' -or !$Text.Contains('วายุน') -or
        !$Text.Contains('Start-Vayun-Demo.cmd') -or $Text -match '(?<!\r)\n' -or !$Text.EndsWith([Environment]::NewLine)) {
        throw 'Changed Demo instructions or encoding.'
    }
} finally {
    Assert-VayunDemoDirectory $FixtureRoot
    [IO.Directory]::Delete($FixtureRoot, $true)
}
Write-Output 'Offline Windows Demo packaging checks passed.'
