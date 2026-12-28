# Offline checks of the speech library download. A miniature checkout uses
# synthetic pins and archives. No request is sent and no library is loaded.
# Runs in Windows PowerShell 5.1 and in PowerShell 7.
$ErrorActionPreference = 'Stop'
$Scripts = Split-Path -Parent $PSScriptRoot
. (Join-Path $Scripts 'windows-speech-wheel.ps1')

function Assert-VayunRefusal([scriptblock]$Operation, [string]$Expected) {
    try { $null = & $Operation } catch {
        if (!$_.Exception.Message.Contains($Expected)) { throw }
        return
    }
    throw "Accepted what should be refused: $Expected"
}
function New-VayunTestWheel($Entries) {
    $Memory = [IO.MemoryStream]::new()
    $Archive = [IO.Compression.ZipArchive]::new($Memory, [IO.Compression.ZipArchiveMode]::Create, $true)
    foreach ($Pair in $Entries) {
        $Writer = $Archive.CreateEntry($Pair[0]).Open()
        $Writer.Write([byte[]]$Pair[1], 0, $Pair[1].Length)
        $Writer.Dispose()
    }
    $Archive.Dispose()
    return ,$Memory.ToArray()
}

# The shipping pins agree with the two other places that check them.
if ($VayunSpeechWheel.Url -cnotmatch '\Ahttps://files\.pythonhosted\.org/packages/[0-9a-f/]+/sherpa_onnx_core-2\.0\.4-py3-none-win_amd64\.whl\z' -or
    $VayunSpeechWheel.Sha256 -cnotmatch '\A[0-9a-f]{64}\z' -or $VayunSpeechFiles.Count -ne 2) { throw 'Unexpected wheel pin.' }
foreach ($File in 'stage-windows-native-deps.ps1', 'build-windows-native-runtime.ps1', 'windows-native-library-notices.ps1') {
    $Text = [IO.File]::ReadAllText((Join-Path $Scripts $File))
    foreach ($Key in $VayunSpeechFiles.Keys) {
        if (!$Text.Contains($Key) -or !$Text.Contains($VayunSpeechFiles[$Key][2])) { throw "Different speech library pin in $File" }
    }
}
$Library = [IO.File]::ReadAllText((Join-Path $Scripts 'windows-speech-wheel.ps1'))
$Tool = [IO.File]::ReadAllText((Join-Path $Scripts 'provision-windows-native-deps.ps1'))
if (!$Library.Contains('AllowAutoRedirect = $false') -or ($Library + $Tool) -match
    'http://|ServerCertificate|SkipCertificateCheck|(?im)^\s*(?:&\s*)?(?:Start-Process|Invoke-Expression|Remove-Item|uv|pip|python|py|npm|npx|dotnet)\b') {
    throw 'The speech library download can skip a check or start a program.'
}
foreach ($Url in 'http://files.pythonhosted.org/packages/a.whl', 'https://files.pythonhosted.org.example/packages/a.whl',
    'https://example.com/a.whl', 'file:///packages/a.whl') {
    Assert-VayunRefusal { Receive-VayunPinnedFile $Url 10 ('0' * 64) } 'Expected a pinned HTTPS download address.'
}

$First = [byte[]](1..200)
$Second = [byte[]](50..90)
$Pins = [ordered]@{
    'windows-speech/lib/onnxruntime.dll' = @('sherpa_onnx/lib/onnxruntime.dll', 200, (Get-VayunBytesHash $First))
    'windows-speech/lib/sherpa-onnx-c-api.dll' = @('sherpa_onnx/lib/sherpa-onnx-c-api.dll', 41, (Get-VayunBytesHash $Second))
}
$Good = @(
    , @('sherpa_onnx/lib/onnxruntime.dll', $First)
    , @('sherpa_onnx/lib/sherpa-onnx-c-api.dll', $Second)
)
$Extra = @(
    , @('sherpa_onnx/__init__.py', [byte[]](1, 2))
    , @('../../outside.dll', [byte[]](3, 4))
)
$Bytes = New-VayunTestWheel ($Good + $Extra)
$Read = Read-VayunWheelFiles $Bytes $Pins
if ($Read.Count -ne 2 -or (Compare-Object $Read['windows-speech/lib/onnxruntime.dll'] $First -SyncWindow 0) -or
    (Compare-Object $Read['windows-speech/lib/sherpa-onnx-c-api.dll'] $Second -SyncWindow 0)) { throw 'Wrong speech library contents.' }
$Longer = [byte[]]::new(201)
$Changed = [byte[]]::new(200)
foreach ($Case in @(
        , @(@(, $Good[0]), 'Missing or repeated speech library')
        , @(($Good + @(, $Good[0])), 'Missing or repeated speech library')
        , @(@(@('SHERPA_ONNX/lib/onnxruntime.dll', $First), $Good[1]), 'Missing or repeated speech library')
        , @(@(@('sherpa_onnx/lib/onnxruntime.dll', $Longer), $Good[1]), 'differs from the pinned version')
        , @(@(@('sherpa_onnx/lib/onnxruntime.dll', $Second), $Good[1]), 'differs from the pinned version')
        , @(@(@('sherpa_onnx/lib/onnxruntime.dll', $Changed), $Good[1]), 'differs from the pinned version'))) {
    $Wheel = New-VayunTestWheel $Case[0]
    Assert-VayunRefusal { Read-VayunWheelFiles $Wheel $Pins } $Case[1]
}

$Temporary = [IO.Path]::GetFullPath([IO.Path]::GetTempPath())
$Leaf = 'vayun-speech-' + [guid]::NewGuid().ToString('N')
$Fixture = [IO.Path]::Combine($Temporary, $Leaf)
New-Item -ItemType Directory -Path (Join-Path $Fixture 'scripts') | Out-Null
try {
    $Run = Join-Path $Fixture 'scripts/provision-windows-native-deps.ps1'
    [IO.File]::WriteAllText($Run, $Tool)
    $Wheel = Join-Path $Fixture 'test.whl'
    [IO.File]::WriteAllBytes($Wheel, $Bytes)
    $Table = foreach ($Key in $Pins.Keys) { "'$Key' = @('$($Pins[$Key][0])', $($Pins[$Key][1]), '$($Pins[$Key][2])')" }
    # Same functions, synthetic pins and an address that must never be used.
    [IO.File]::WriteAllText((Join-Path $Fixture 'scripts/windows-speech-wheel.ps1'), $Library + @"

`$VayunSpeechWheel = @{ Url = 'https://invalid.example/none'; Size = $($Bytes.Length); Sha256 = '$(Get-VayunBytesHash $Bytes)' }
`$VayunSpeechFiles = [ordered]@{
$($Table -join "`n")
}
"@)
    $Build = [IO.Path]::GetFullPath((Join-Path $Fixture 'build'))
    foreach ($Bad in 'native-deps', '../native-deps-01', 'native-deps-1/..', 'NATIVE-DEPS-01', 'other', '') {
        Assert-VayunRefusal { & $Run -Name $Bad -Wheel $Wheel } 'Expected a -Name such as native-deps-02.'
    }
    Assert-VayunRefusal { & $Run } 'Expected a pinned HTTPS download address.'
    $Broken = Join-Path $Fixture 'broken.whl'
    [IO.File]::WriteAllBytes($Broken, [byte[]]::new($Bytes.Length))
    Assert-VayunRefusal { & $Run -Wheel $Broken } 'The given speech library wheel differs from the pinned version.'
    [IO.File]::WriteAllBytes($Broken, [byte[]]::new(3))
    Assert-VayunRefusal { & $Run -Wheel $Broken } 'The given speech library wheel differs from the pinned version.'
    if (Get-ChildItem -LiteralPath $Build -Force) { throw 'A refused wheel left files behind.' }

    Push-Location -LiteralPath $Fixture
    try { & $Run -Wheel test.whl } finally { Pop-Location } # relative to the folder of the caller
    & $Run -Wheel $Wheel   # already complete
    & $Run                 # and needs no download then
    & $Run -Name native-deps-02 -Wheel $Wheel
    Assert-VayunRefusal { & $Run -Name native-deps-02 -Wheel $Wheel } 'Choose a fresh dependency name.'
    $Expected = 'native-deps-02', 'native-deps-02/windows-speech', 'native-deps-02/windows-speech/lib',
        'native-deps-02/windows-speech/lib/onnxruntime.dll', 'native-deps-02/windows-speech/lib/sherpa-onnx-c-api.dll',
        'windows-speech', 'windows-speech/lib', 'windows-speech/lib/onnxruntime.dll', 'windows-speech/lib/sherpa-onnx-c-api.dll'
    $Actual = Get-ChildItem -LiteralPath $Build -Force -Recurse |
        ForEach-Object { $_.FullName.Substring($Build.Length + 1).Replace('\', '/') } | Sort-Object
    if (Compare-Object $Expected @($Actual) -CaseSensitive) { throw 'Unexpected files beside the two speech libraries.' }

    # An existing folder with anything else in it is reported and left alone.
    $Dll = Join-Path $Build 'windows-speech/lib/onnxruntime.dll'
    [IO.File]::WriteAllBytes($Dll, [byte[]]::new(200))
    Assert-VayunRefusal { & $Run -Wheel $Wheel } 'differs from the pinned version'
    if ([IO.File]::ReadAllBytes($Dll)[0] -ne 0) { throw 'A refused folder was changed.' }
    [IO.File]::WriteAllBytes($Dll, $First)
    $Other = Join-Path $Build 'windows-speech/lib/sherpa-onnx-cxx-api.dll'
    [IO.File]::WriteAllText($Other, 'keep')
    Assert-VayunRefusal { & $Run -Wheel $Wheel } 'Unexpected entry'
    if ([IO.File]::ReadAllText($Other) -cne 'keep') { throw 'A refused folder was changed.' }
} finally {
    $Item = Get-Item -LiteralPath $Fixture -Force
    if ($Item.FullName -cne [IO.Path]::Combine($Temporary, $Leaf) -or
        $Item.Attributes -band [IO.FileAttributes]::ReparsePoint) { throw 'Unexpected speech fixture path.' }
    Remove-Item -LiteralPath $Item.FullName -Recurse -Force
}
Write-Output 'Windows speech library download checks passed.'
