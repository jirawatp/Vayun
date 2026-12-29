# Offline checks for the three Windows build scripts. Never run a binary.
$ErrorActionPreference = 'Stop'
$Scripts = Split-Path -Parent $PSScriptRoot
$Checkout = Split-Path -Parent $Scripts
. (Join-Path $Scripts 'windows-artifact.ps1')

function Assert-VayunRejection([scriptblock]$Operation, [string]$Expected) {
    try {
        & $Operation
    } catch {
        if ($_.Exception.Message -cne $Expected) { throw 'Unexpected Windows artifact check error.' }
        return
    }
    throw 'An invalid Windows artifact was accepted.'
}

function Write-VayunFixture([string]$Path, [byte[]]$Payload, [int]$At = 401) {
    # A PE32+ header with synthetic strings at arbitrary byte offsets
    # beyond the data directories, which end at byte 384.
    $Image = [byte[]]::new($At + $Payload.Length)
    $Image[0] = 0x4d
    $Image[1] = 0x5a
    $Image[60] = 128
    $Image[128] = 0x50
    $Image[129] = 0x45
    $Image[132] = 0x64
    $Image[133] = 0x86
    $Image[152] = 0x0b
    $Image[153] = 2
    $Payload.CopyTo($Image, $At)
    [IO.File]::WriteAllBytes($Path, $Image)
}

$Fixture = [IO.Path]::GetTempFileName()
try {
    Write-VayunFixture $Fixture ([Text.Encoding]::UTF8.GetBytes('/build/home/.cargo /build/vayun/src-tauri'))
    Assert-VayunExecutable $Fixture
    foreach ($Base in $HOME, $Checkout) {
        foreach ($Slash in '/', '\') {
            $Source = $Base.Replace('\', $Slash).Replace('/', $Slash).ToUpperInvariant() + $Slash + 'src'
            foreach ($Encoding in [Text.Encoding]::UTF8, [Text.Encoding]::Unicode) {
                foreach ($Offset in 401, 402) {
                    Write-VayunFixture $Fixture ($Encoding.GetBytes($Source)) $Offset
                    Assert-VayunRejection { Assert-VayunExecutable $Fixture } 'Application contains a local build path.'
                    Assert-VayunRejection { Assert-VayunExecutable $Fixture -AllowProfiler } 'Application contains a local build path.'
                }
            }
        }
    }
    # The app holds both switches of its driver. Another program need not.
    $Driver = '--desktop-driver and --desktop-stream'
    Write-VayunFixture $Fixture ([Text.Encoding]::UTF8.GetBytes($Driver))
    Assert-VayunExecutable $Fixture -Desktop
    foreach ($Switch in '--desktop-driver', '--desktop-stream') {
        Write-VayunFixture $Fixture ([Text.Encoding]::UTF8.GetBytes($Driver.Replace($Switch, '--desktop')))
        Assert-VayunRejection { Assert-VayunExecutable $Fixture -Desktop } "The app does not hold its desktop driver: $Switch"
        Assert-VayunExecutable $Fixture
    }
    # The Demo has the driver's switches too, and is packaged by a script of its own.
    Write-VayunFixture $Fixture ([Text.Encoding]::UTF8.GetBytes("$Driver VAYUN_PORTABLE_RUST_DEMO_V1"))
    Assert-VayunRejection { Assert-VayunExecutable $Fixture -Desktop } 'The offline Demo cannot take the place of the app.'
    Assert-VayunExecutable $Fixture
    Write-VayunFixture $Fixture ([byte[]]::new(64))
    Assert-VayunExecutable $Fixture
    Assert-VayunRejection { Assert-VayunExecutable $Fixture -Desktop } 'The app does not hold its desktop driver: --desktop-driver'

    # Names that a program for the old worker or the C# driver holds, as they
    # stood in real builds. Both text encodings and both slashes count.
    $Known = [ordered]@{
        'bridge/runtime/python.exe' = 'python.exe'; 'pythonw.exe' = 'pythonw.exe'; 'runtime/python312.dll' = 'python312'; 'pyvenv.cfg' = 'pyvenv.cfg'
        'Lib/site-packages/' = 'site-packages'; '-m openskydive_bridge.__main__' = 'openskydive_bridge.__main__'
        'bridge/openskydive_bridge/__main__.py' = 'openskydive_bridge/__main__'; 'openskydive_bridge.doctor' = 'openskydive_bridge.doctor'
        'openskydive_bridge.runtime_probe' = 'openskydive_bridge.runtime_probe'; 'openskydive_bridge.voice_models' = 'openskydive_bridge.voice_models'
        'PYTHONUNBUFFERED' = 'PYTHONUNBUFFERED'; 'PYTHONNOUSERSITE' = 'PYTHONNOUSERSITE'
        'windows-driver/os_adapter/windows/.build' = 'windows-driver'; 'computer-use-driver.exe' = 'computer-use-driver'
        'computer-use-capture.exe' = 'computer-use-capture'; 'computer-use-child-session.exe' = 'computer-use-child-session'
        'Interop.NativeUIA.dll' = 'Interop.NativeUIA'; 'bridge/screen-stream-win/x' = 'screen-stream-win'; 'vayun-screen-stream.exe' = 'vayun-screen-stream'
        'openskydive_bridge/vayun_speech.dll' = 'vayun_speech.dll'; 'openskydive_bridge/vayun_vision.dll' = 'vayun_vision.dll'
    }
    if (Compare-Object @($Known.Values) $VayunRetiredReferences) { throw 'A retired reference has no example.' }
    foreach ($Text in $Known.Keys) {
        foreach ($Form in $Text, $Text.Replace('/', '\'), $Text.ToUpperInvariant()) {
            foreach ($Encoding in [Text.Encoding]::UTF8, [Text.Encoding]::Unicode) {
                $Payload = [byte[]]([Text.Encoding]::UTF8.GetBytes($Driver) + $Encoding.GetBytes($Form))
                foreach ($Offset in 401, 402) {
                    Write-VayunFixture $Fixture $Payload $Offset
                    Assert-VayunRejection { Assert-VayunExecutable $Fixture -Desktop } "Application refers to the retired Python or C# runtime: $($Known[$Text])"
                }
            }
        }
        Write-VayunFixture $Fixture ([Text.Encoding]::UTF8.GetBytes($Text))
        foreach ($Profiler in $false, $true) {
            Assert-VayunRejection { Assert-VayunExecutable $Fixture -AllowProfiler:$Profiler } "Application refers to the retired Python or C# runtime: $($Known[$Text])"
        }
    }
    # What the app still names. Its provider list keeps the old folder.
    foreach ($Text in 'bridge/openskydive_bridge/providers.json', 'openskydive_bridge.', 'python', 'https://www.python.org/', 'computer-use',
        'bridge/windows-speech/lib/sherpa-onnx-c-api.dll', 'windows driver', 'vayun_speech::sherpa', 'vayun_vision') {
        Write-VayunFixture $Fixture ([Text.Encoding]::UTF8.GetBytes("$Driver $Text"))
        Assert-VayunExecutable $Fixture -Desktop
    }

    # The report of Cargo about the finished program, with one part changed.
    $Report = @{ executable = 'C:\x\vayun.exe'; profile = @{ test = $false }; features = @() }
    function Test-VayunReport([hashtable]$Change) {
        $Data = $Report.Clone()
        foreach ($Key in $Change.Keys) { $Data[$Key] = $Change[$Key] }
        return Test-VayunDesktopArtifact ($Data | ConvertTo-Json -Depth 3 | ConvertFrom-Json) 'C:\x\vayun.exe'
    }
    foreach ($Change in @{}, @{ features = @('default') }) {
        if (!(Test-VayunReport $Change)) { throw 'Refused a release build of the app.' }
    }
    foreach ($Change in @{ executable = $null }, @{ executable = 'C:\x\deps\vayun.exe' }, @{ profile = @{ test = $true } }, @{ profile = $null },
        @{ features = $null }, @{ features = @('default', 'portable-demo') }, @{ features = @('mcp-launcher', 'mcp-profiler') },
        @{ features = @(, 'mcp-profiler') }, @{ features = @(, 'qa-agent') }) {
        if (Test-VayunReport $Change) { throw 'Accepted another build as the app.' }
    }

    Write-VayunFixture $Fixture ([Text.Encoding]::ASCII.GetBytes('VAYUN_MCP_PROFILE'))
    Assert-VayunRejection { Assert-VayunExecutable $Fixture } 'A profiling binary cannot be packaged.'
    Assert-VayunExecutable $Fixture -AllowProfiler
    [IO.File]::WriteAllBytes($Fixture, [byte[]]@(77, 90))
    Assert-VayunRejection { Assert-VayunExecutable $Fixture } 'Expected an x64 PE application.'
    $Bad = [byte[]]::new(128)
    $Bad[0] = 77
    $Bad[1] = 90
    $Bad[60] = 127
    [IO.File]::WriteAllBytes($Fixture, $Bad)
    Assert-VayunRejection { Assert-VayunExecutable $Fixture } 'Expected an x64 PE application.'

    # Directory 14 starts at PE + 248 and PE + 132 counts the directories.
    Write-VayunFixture $Fixture ([byte[]]::new(64))
    $Native = [IO.File]::ReadAllBytes($Fixture)
    $Native[128 + 132] = 16
    Assert-VayunNativeImage $Native
    foreach ($At in 248, 251, 252, 255) {
        $Managed = [byte[]]$Native.Clone()
        $Managed[128 + $At] = 1
        [IO.File]::WriteAllBytes($Fixture, $Managed)
        Assert-VayunRejection { Assert-VayunNativeImage $Managed } 'A managed .NET image cannot be packaged.'
        Assert-VayunRejection { Assert-VayunExecutable $Fixture } 'A managed .NET image cannot be packaged.'
        Assert-VayunRejection { Assert-VayunExecutable $Fixture -AllowProfiler } 'A managed .NET image cannot be packaged.'
        $Managed[128 + 132] = 15
        Assert-VayunRejection { Assert-VayunNativeImage $Managed } 'A managed .NET image cannot be packaged.'
        # Fewer than 15 directories cannot describe a CLR header.
        $Managed[128 + 132] = 14
        Assert-VayunNativeImage $Managed
    }
    $Short = [byte[]]::new(383)
    [Array]::Copy($Native, $Short, 383)
    Assert-VayunRejection { Assert-VayunNativeImage $Short } 'Expected an x64 PE application.'

    foreach ($Name in 'vayun.exe', 'vayun-mcp.exe', 'LICENSE', 'NOTICE', 'THIRD_PARTY_LICENSES.txt',
        'bridge/openskydive_bridge/providers.json', 'bridge/windows-speech/lib/onnxruntime.dll',
        'bridge\windows-speech\lib\sherpa-onnx-c-api.dll') {
        if (Test-VayunRetiredName $Name) { throw "Refused a shipped name: $Name" }
    }
    foreach ($Name in 'bridge/runtime/LICENSE.txt', 'bridge\runtime', 'x/.venv/a', 'a/__pycache__/b', 'python312.dll', 'PYTHON3.DLL',
        'a/b.py', 'a/b.pyd', 'a/b.pyc', 'a/B.PYW', 'python312.zip', 'data.zip', 'Capture.cs', 'driver.exe.config',
        'computer-use-driver.exe', 'bridge/computer-use-capture.exe', 'bridge\Computer-Use-child-session.exe',
        'Interop.NativeUIA.dll', 'bridge/windows-driver/backend.json', 'bridge\screen-stream-win\any.txt',
        'bridge/vayun-screen-stream.exe', 'bridge/openskydive_bridge/vayun_speech.dll', 'bridge\openskydive_bridge\Vayun_Vision.dll', 'vayun_vision.dll') {
        if (!(Test-VayunRetiredName $Name)) { throw "Accepted a retired name: $Name" }
    }

    $Overlay = Join-Path $Checkout 'src-tauri/tauri.native-runtime.conf.json'
    $Text = Get-VayunIsolatedConfig $Overlay
    if ($Text -cne (Get-Content -LiteralPath $Overlay -Raw)) { throw 'Unexpected resource overlay.' }
    foreach ($Replacement in '{}', '["unwanted"]', 'null') {
        foreach ($Key in 'resources', 'externalBin') {
            $Changed = $Text -replace ('"' + $Key + '"\s*:\s*\[\]'), ('"' + $Key + '":' + $Replacement)
            [IO.File]::WriteAllText($Fixture, $Changed)
            Assert-VayunRejection { Get-VayunIsolatedConfig $Fixture } 'Invalid native Tauri overlay.'
        }
    }
} finally {
    Remove-Item -LiteralPath $Fixture
}
Write-Output 'Windows executable and resource isolation checks passed.'
