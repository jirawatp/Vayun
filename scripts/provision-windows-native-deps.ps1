# Provide the two native speech libraries that the Windows app ships.
# Download one pinned wheel, check it and keep only two pinned DLLs. No
# interpreter or package manager is needed and nothing in the wheel is run.
#   scripts\provision-windows-native-deps.ps1                      build\windows-speech, for build-exe.ps1
#   scripts\provision-windows-native-deps.ps1 -Name native-deps-02  a fresh set for the native QA package
#   -Wheel C:\path\to\the.whl  reads the same wheel from a file instead of downloading it
[CmdletBinding(PositionalBinding = $false)]
param([string]$Name, [string]$Wheel)
$ErrorActionPreference = 'Stop'
if ($PSBoundParameters.ContainsKey('Name') -and $Name -cnotmatch '\Anative-deps-[0-9]{1,6}\z') {
    throw 'Expected a -Name such as native-deps-02.'
}
. (Join-Path $PSScriptRoot 'windows-speech-wheel.ps1')
$Root = [IO.Path]::GetFullPath((Split-Path -Parent $PSScriptRoot))
$Build = Join-Path $Root 'build'

function Assert-VayunSpeechEntry([string]$Path, [switch]$Directory) {
    # Check each part below the checkout before opening the last one.
    $At = $Root
    if (!$Path.StartsWith($Root, [StringComparison]::Ordinal)) { throw "Speech library path outside the checkout: $Path" }
    foreach ($Part in $Path.Substring($Root.Length).TrimStart('/', '\') -split '[/\\]') {
        $At = Join-Path $At $Part
        $Item = Get-Item -LiteralPath $At -Force
        if ($Item.Attributes -band [IO.FileAttributes]::ReparsePoint) { throw "Redirected speech library path: $At" }
        if ($Item.PSIsContainer -ne ($At -cne $Path -or $Directory.IsPresent)) { throw "Unexpected entry: $At" }
        if (!$Item.PSIsContainer -and $Item.LinkType) { throw "Linked speech library: $At" }
    }
}

function Assert-VayunSpeechSet([string]$Folder) {
    # An existing set must hold exactly the two pinned files.
    $Allowed = @{ '' = @('lib'); 'lib' = @('onnxruntime.dll', 'sherpa-onnx-c-api.dll') }
    foreach ($Sub in '', 'lib') {
        $Dir = if ($Sub) { Join-Path $Folder $Sub } else { $Folder }
        Assert-VayunSpeechEntry $Dir -Directory
        foreach ($Entry in Get-ChildItem -Force -LiteralPath $Dir) {
            if ($Entry.Name -cnotin $Allowed[$Sub]) { throw "Unexpected entry: $($Entry.FullName)" }
        }
    }
    foreach ($Key in $VayunSpeechFiles.Keys) {
        $Path = Join-Path (Split-Path -Parent $Folder) $Key
        $Path = [IO.Path]::GetFullPath($Path)
        if (![IO.File]::Exists($Path)) { throw "Missing speech library: $Path" }
        Assert-VayunSpeechEntry $Path
        $File, $Size, $Sha256 = $VayunSpeechFiles[$Key]
        if ([IO.FileInfo]::new($Path).Length -ne $Size) { throw "The speech library $Path differs from the pinned version." }
        Assert-VayunPinnedBytes ([IO.File]::ReadAllBytes($Path)) $Size $Sha256 "The speech library $Path"
    }
}

if (!(Test-Path -LiteralPath $Build)) { New-Item -ItemType Directory -Path $Build | Out-Null }
Assert-VayunSpeechEntry $Build -Directory
# Publish a whole folder with one rename. An existing one is checked, never
# repaired, so a file somebody else put there is not lost.
$Output = Join-Path $Build $(if ($Name) { $Name } else { 'windows-speech' })
$Set = if ($Name) { Join-Path $Output 'windows-speech' } else { $Output }
if (Get-Item -LiteralPath $Output -Force -ErrorAction SilentlyContinue) {
    if ($Name) { throw 'Choose a fresh dependency name.' }
    try { Assert-VayunSpeechSet $Set } catch {
        throw "$($_.Exception.Message) Move build/windows-speech away and run this again."
    }
    Write-Host 'The pinned Windows speech libraries are already in build/windows-speech.'
    return
}
if ($Wheel) {
    $Path = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($Wheel)
    if ([IO.FileInfo]::new($Path).Length -ne $VayunSpeechWheel.Size) { throw 'The given speech library wheel differs from the pinned version.' }
    $Bytes = [IO.File]::ReadAllBytes($Path)
    Assert-VayunPinnedBytes $Bytes $VayunSpeechWheel.Size $VayunSpeechWheel.Sha256 'The given speech library wheel'
} else {
    Write-Host "Downloading $($VayunSpeechWheel.Url)"
    $Bytes = Receive-VayunPinnedFile $VayunSpeechWheel.Url $VayunSpeechWheel.Size $VayunSpeechWheel.Sha256
}
$Files = Read-VayunWheelFiles $Bytes $VayunSpeechFiles

$Work = Join-Path $Build "speech-libraries-work-$([guid]::NewGuid().ToString('N'))"
New-Item -ItemType Directory -Path (Join-Path $Work 'windows-speech/lib') | Out-Null
foreach ($Key in $VayunSpeechFiles.Keys) {
    $Stream = [IO.File]::Open((Join-Path $Work $Key), [IO.FileMode]::CreateNew, [IO.FileAccess]::Write, [IO.FileShare]::None)
    try { $Stream.Write($Files[$Key], 0, $Files[$Key].Length) } finally { $Stream.Dispose() }
}
Assert-VayunSpeechSet (Join-Path $Work 'windows-speech')
if ($Name) {
    [IO.Directory]::Move($Work, $Output)
} else {
    [IO.Directory]::Move((Join-Path $Work 'windows-speech'), $Output)
    [IO.Directory]::Delete($Work, $false)
}
Write-Host "Provided the two pinned Windows speech libraries in $(if ($Name) { "build/$Name/windows-speech" } else { 'build/windows-speech' })."
