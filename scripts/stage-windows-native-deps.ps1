# Offline development inputs only. Copy eight pinned files from an earlier
# native package. Never run a helper, unpack an archive or modify a release.
# -SourceName native-runtime-07 -Name native-deps-01
# -AuditOnly with either name checks the corresponding tree without writing.
[CmdletBinding()]
param([string]$SourceName, [string]$Name, [switch]$AuditOnly)
$ErrorActionPreference = 'Stop'
if ($env:OS -ne 'Windows_NT' -or ![Environment]::Is64BitProcess) { throw 'Requires x64 Windows.' }
if (($SourceName -and $SourceName -cnotmatch '\Anative-runtime(?:-[0-9]{1,6})?\z') -or
    ($Name -and $Name -cnotmatch '\Anative-deps-[0-9]{1,6}\z') -or
    ($AuditOnly -and ([bool]$Name -eq [bool]$SourceName)) -or
    (!$AuditOnly -and (!$SourceName -or !$Name))) {
    throw 'Give a native-runtime source and a fresh native-deps name, or one name with -AuditOnly.'
}

$Root = [IO.Path]::GetFullPath((Split-Path -Parent $PSScriptRoot))
$Build = Join-Path $Root 'build'
# Exact Windows x64 files in the reviewed native-runtime-07 snapshot.
# A different build of the same protocol must receive separate review.
$Revision = 'a42ba925ad758566959737faf4af3d5f4f3e957c'
$Pins = [ordered]@{
    'windows-driver/backend.json' = @(631, '9c25130e0bfa91efaef9aeae3e1e517e2416b1e207fea006c8401c9f2735ef48')
    'windows-driver/manifest.json' = @(565, '8bbd582b1c9f7fac3af8e4daa5f7b75c3b3786060c23fa48a80d8c09a80b7211')
    'windows-driver/os_adapter/windows/.build/Interop.NativeUIA.dll' = @(147456, 'e179555316330f6212567d25e5d6c92bc51ac4906449d906e0fb6f139d1ad949')
    'windows-driver/os_adapter/windows/.build/computer-use-capture.exe' = @(29184, '62cc33c8c96396db99b0cbdec9c73a61587d246c7c53b36d6649d85d45bd67bb')
    'windows-driver/os_adapter/windows/.build/computer-use-child-session.exe' = @(22016, 'f5ff3192ff5c3d77711ff0ae4d42bee3cad0cb94edc43ad76521db532a56073f')
    'windows-driver/os_adapter/windows/.build/computer-use-driver.exe' = @(882688, '8829e7f7a4a41f1ef3866976c92960273e39fbbd63146643e222cd0d033496a0')
    # sherpa-onnx and sherpa-onnx-core 2.0.4, Windows x64.
    'windows-speech/lib/onnxruntime.dll' = @(17799168, '7f66f939a881baf4f46a2216496798edf4a1429878b646d12674aa62f27d8a25')
    'windows-speech/lib/sherpa-onnx-c-api.dll' = @(5864960, 'ed3560d8abd22766f97c873c00e51701fa92be2a2b9a20646e21a8cde681fb6a')
}
$Folders = @('windows-driver', 'windows-driver/os_adapter', 'windows-driver/os_adapter/windows',
    'windows-driver/os_adapter/windows/.build', 'windows-speech', 'windows-speech/lib')

function Assert-VayunLocalEntry([string]$Path, [switch]$Directory) {
    # Walk from a local fixed drive before reading any nested entry. Reject
    # offline and recall-on-access placeholders too, even without a link.
    $Full = [IO.Path]::GetFullPath($Path)
    $Drive = [IO.Path]::GetPathRoot($Full)
    if ($Drive -notmatch '\A[A-Za-z]:\\\z' -or [IO.DriveInfo]::new($Drive).DriveType -ne [IO.DriveType]::Fixed) {
        throw 'Native dependencies must be on a local fixed drive.'
    }
    $At = $Drive
    foreach ($Part in $Full.Substring($Drive.Length).Split('\')) {
        $At = Join-Path $At $Part
        $Attributes = [IO.File]::GetAttributes($At)
        if ([int]$Attributes -band 0x441400) { throw 'Redirected or offline dependency entry.' }
        $IsFolder = [bool]($Attributes -band [IO.FileAttributes]::Directory)
        if ($IsFolder -ne ($At -cne $Full -or $Directory.IsPresent)) { throw 'Wrong dependency entry type.' }
    }
    if (!$Directory -and (Get-Item -LiteralPath $Full -Force).LinkType) { throw 'Linked dependency file.' }
}

function Read-VayunDependencySet([string]$Base, [switch]$Exact) {
    Assert-VayunLocalEntry $Base -Directory
    $Known = $Folders + @($Pins.Keys)
    $Check = if ($Exact) { @('') + $Folders } else { $Folders }
    foreach ($Folder in $Check) {
        $Dir = if ($Folder) { Join-Path $Base $Folder } else { $Base }
        Assert-VayunLocalEntry $Dir -Directory
        foreach ($Entry in Get-ChildItem -Force -LiteralPath $Dir) {
            $Relative = if ($Folder) { "$Folder/$($Entry.Name)" } else { $Entry.Name }
            if ($Relative -cnotin $Known) { throw 'Unexpected native dependency entry.' }
        }
    }
    # Hold only the verified bytes (about 24 MiB). Never reopen a source
    # for copying and never use a path supplied by either JSON file.
    $Files = @{}
    $Digest = [Security.Cryptography.SHA256]::Create()
    try {
        foreach ($Key in $Pins.Keys) {
            $Path = Join-Path $Base $Key
            Assert-VayunLocalEntry $Path
            $Reader = [IO.BinaryReader]::new([IO.File]::OpenRead($Path))
            try {
                $Size = $Pins[$Key][0]
                if ($Reader.BaseStream.Length -ne $Size) { throw 'Unexpected native dependency size.' }
                $Bytes = $Reader.ReadBytes($Size)
            } finally { $Reader.Dispose() }
            $Hash = [BitConverter]::ToString($Digest.ComputeHash($Bytes)).Replace('-', '').ToLowerInvariant()
            if ($Bytes.Length -ne $Size -or $Hash -cne $Pins[$Key][1]) { throw 'Unrecognized native dependency hash.' }
            $Files[$Key] = $Bytes
        }
    } finally { $Digest.Dispose() }

    $Backend = [Text.Encoding]::UTF8.GetString($Files['windows-driver/backend.json']) | ConvertFrom-Json
    $Manifest = [Text.Encoding]::UTF8.GetString($Files['windows-driver/manifest.json']) | ConvertFrom-Json
    if ($Backend.format -ne 1 -or $Backend.protocol -ne 6 -or $Backend.target -cne 'windows-x86_64' -or
        @($Backend.files.PSObject.Properties).Count -ne 4 -or @($Manifest.PSObject.Properties).Count -ne 5 -or
        $Manifest.'backend.json' -cne $Pins['windows-driver/backend.json'][1]) {
        throw 'Wrong driver version or manifest.'
    }
    foreach ($Key in $Pins.Keys) {
        if (!$Key.StartsWith('windows-driver/os_adapter/', [StringComparison]::Ordinal)) { continue }
        $Relative = $Key.Substring('windows-driver/'.Length)
        $Mode = if ($Key.EndsWith('.dll')) { 420 } else { 493 }
        if ($Backend.files.$Relative.mode -ne $Mode -or $Backend.files.$Relative.sha256 -cne $Pins[$Key][1] -or
            $Manifest.$Relative -cne $Pins[$Key][1]) { throw 'Driver metadata does not match pinned inputs.' }
    }
    return $Files
}

Assert-VayunLocalEntry $Build -Directory
$Ref = Join-Path $PSScriptRoot 'computer-use.ref'
Assert-VayunLocalEntry $Ref
if ((Get-Item -LiteralPath $Ref).Length -gt 4096 -or
    (([IO.File]::ReadAllLines($Ref) -match '^ref=') -join '') -cne "ref=$Revision") {
    throw 'Review the updated computer-use revision before staging native dependencies.'
}
if ($Name) { $Output = Join-Path $Build $Name }
if (!$AuditOnly -and [IO.Directory]::GetFileSystemEntries($Build, $Name).Length) {
    throw 'Choose a fresh dependency name.'
}
if ($SourceName) {
    $Source = Join-Path (Join-Path $Build $SourceName) 'bridge'
    $Contents = Read-VayunDependencySet $Source
} else {
    $Contents = Read-VayunDependencySet $Output -Exact
}
if ($AuditOnly) {
    Write-Output 'Verified the eight native Windows dependencies.'
    return
}

# Publish only a complete, independently rechecked tree. A failed stage
# leaves its isolated work folder available for inspection, never an overwrite.
$Stage = Join-Path $Build "$Name-work-$([Guid]::NewGuid().ToString('N'))"
foreach ($Destination in $Stage, $Output) {
    if ([IO.Path]::GetDirectoryName([IO.Path]::GetFullPath($Destination)) -cne $Build) {
        throw 'Invalid dependency destination.'
    }
}
New-Item -ItemType Directory -Path $Stage | Out-Null
Assert-VayunLocalEntry $Stage -Directory
foreach ($Folder in $Folders) {
    $Dir = Join-Path $Stage $Folder
    Assert-VayunLocalEntry ([IO.Path]::GetDirectoryName($Dir)) -Directory
    New-Item -ItemType Directory -Path $Dir | Out-Null
    Assert-VayunLocalEntry $Dir -Directory
}
foreach ($Key in $Pins.Keys) {
    $Path = Join-Path $Stage $Key
    Assert-VayunLocalEntry ([IO.Path]::GetDirectoryName($Path)) -Directory
    $Stream = [IO.File]::Open($Path, [IO.FileMode]::CreateNew, [IO.FileAccess]::Write, [IO.FileShare]::None)
    try { $Stream.Write($Contents[$Key], 0, $Contents[$Key].Length) } finally { $Stream.Dispose() }
}
[void](Read-VayunDependencySet $Stage -Exact)
[IO.Directory]::Move($Stage, $Output)
Write-Output "Staged the eight native Windows dependencies in build/$Name."
