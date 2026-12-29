# Run the standard Windows build scripts in a miniature checkout. Functions
# stand in for Cargo, Node.js and npm, so nothing is compiled, downloaded,
# packed or installed. Runs in Windows PowerShell 5.1 and in PowerShell 7.
$ErrorActionPreference = 'Stop'
$Scripts = Split-Path -Parent $PSScriptRoot
$Root = Split-Path -Parent $Scripts
$Slash = [IO.Path]::DirectorySeparatorChar

function Assert-VayunRefusal([scriptblock]$Operation, [string]$Expected) {
    try { $null = & $Operation } catch {
        if (!$_.Exception.Message.Contains($Expected)) { throw }
        return
    }
    throw "Accepted what should be refused: $Expected"
}
# The switches of the desktop driver, which the app has to hold.
$Driver = '--desktop-driver --desktop-stream'
function New-VayunTestImage([string]$Path, [byte]$Tag, [switch]$Managed, [string]$Text = '') {
    $Image = [byte[]]::new(512 + $Text.Length)
    [Text.Encoding]::ASCII.GetBytes($Text).CopyTo($Image, 512)
    foreach ($Pair in @(0, 0x4d), @(1, 0x5a), @(60, 128), @(128, 0x50), @(129, 0x45), @(132, 0x64), @(133, 0x86),
        @(152, 0x0b), @(153, 2), @(260, 16), @(500, $Tag)) { $Image[$Pair[0]] = $Pair[1] }
    if ($Managed) { $Image[376] = 8 }
    [void][IO.Directory]::CreateDirectory([IO.Path]::GetDirectoryName($Path))
    [IO.File]::WriteAllBytes($Path, $Image)
}
function Write-VayunTestFile([string]$Path, [string]$Text) {
    [void][IO.Directory]::CreateDirectory([IO.Path]::GetDirectoryName($Path))
    [IO.File]::WriteAllText($Path, $Text)
}

$Temporary = [IO.Path]::GetFullPath([IO.Path]::GetTempPath())
# A space, quoting characters and a Thai word, which the console encoding set
# below cannot hold.
$Thai = -join [char[]](0x0E07, 0x0E32, 0x0E19)
$Leaf = "vayun & co's $Thai " + [guid]::NewGuid().ToString('N')
$Fixture = [IO.Path]::Combine($Temporary, $Leaf)
New-Item -ItemType Directory -Path $Fixture | Out-Null
$Before = (Get-Location).Path
$EncodingBefore = [Console]::OutputEncoding
$State = @{ Calls = [Collections.Generic.List[string]]::new(); Features = @('default'); Protocol = @('custom-protocol'); Text = $Driver; Packed = ''
    Skip = ''; Extra = @(); Managed = $false; Setup = $true; Exit = 0; Encodings = @(); Respell = $false }

# Stand-ins. Child scripts resolve these functions before a program on PATH.
function npm { $State.Calls.Add("npm $args"); $global:LASTEXITCODE = 0 }
function cargo {
    $State.Calls.Add("cargo $args")
    $global:LASTEXITCODE = 0
}
function node {
    $State.Calls.Add("node $args")
    $Release = Join-Path $Fixture 'src-tauri/target/release'
    $Sources = [ordered]@{ '../bridge/openskydive_bridge/providers.json' = 'bridge/openskydive_bridge/providers.json' }
    for ($At = 0; $At -lt $args.Count; $At++) {
        if ($args[$At] -ceq '--config' -and $args[$At + 1] -like '*.conf.json') {
            $Map = ([IO.File]::ReadAllText((Join-Path $Fixture $args[$At + 1])) | ConvertFrom-Json).bundle.resources
            foreach ($Entry in $Map.PSObject.Properties) { $Sources[$Entry.Name] = $Entry.Value }
        }
    }
    $Desktop = [IO.Path]::GetFullPath((Join-Path $Release 'vayun.exe'))
    if ($args[1] -ceq 'build') {
        $State.Encodings += [Console]::OutputEncoding.WebName
        New-VayunTestImage $Desktop 1 -Managed:$State.Managed -Text $State.Text
        foreach ($Key in $Sources.Keys) {
            if ($Sources[$Key] -ceq $State.Skip) { continue }
            $Copy = Join-Path $Release $Sources[$Key]
            [void][IO.Directory]::CreateDirectory([IO.Path]::GetDirectoryName($Copy))
            [IO.File]::Copy((Join-Path (Join-Path $Fixture 'src-tauri') $Key), $Copy, $true)
        }
        '    Finished frontend'
        @{ reason = 'compiler-artifact'; target = @{ name = 'tauri'; kind = @('lib') }; features = $State.Protocol } | ConvertTo-Json -Depth 5 -Compress |
            ForEach-Object { $_ -replace '^\{', '{"reason":"compiler-artifact",' -replace ',"reason":"compiler-artifact"', '' }
        [ordered]@{ reason = 'compiler-artifact'; target = @{ name = 'vayun'; kind = @('bin') }; profile = @{ test = $false }
            features = $State.Features; executable = $Desktop } | ConvertTo-Json -Depth 5 -Compress
    } else {
        $Lines = @('!define PRODUCTNAME "Vayun"', '!define BUNDLEID "com.jirawatp.vayun"', '!define VERSION "0.3.0"', '!define MAINBINARYNAME "vayun"',
            "!define MAINBINARYSRCPATH `"$Desktop`"", '!define INSTALLWEBVIEW2MODE "downloadBootstrapper"',
            "!include `"$([IO.Path]::GetFullPath((Join-Path $Fixture 'src-tauri/windows/installer-hooks.nsh')))`"", 'File "${MAINBINARYSRCPATH}"')
        # Tauri resolves the hook on the disk, so its letters can differ in case.
        if ($State.Respell) { $Lines[-2] = $Lines[-2].ToUpperInvariant().Replace('!INCLUDE', '!include') }
        foreach ($Key in $Sources.Keys) {
            $Lines += "File /a `"/oname=$($Sources[$Key].Replace('/', '\'))`" `"$((Join-Path (Join-Path $Fixture 'src-tauri') $Key).Replace('/', $Slash))`""
        }
        Write-VayunTestFile (Join-Path $Release 'nsis/x64/installer.nsi') (($Lines + $State.Extra) -join "`r`n")
        # Tauri marks the program with the kind of its package before it packs it.
        if ($State.Packed) { New-VayunTestImage $Desktop 1 -Text $State.Packed }
        if ($State.Setup) { Write-VayunTestFile (Join-Path $Release 'bundle/nsis/Vayun_0.3.0_x64-setup.exe') 'setup' }
    }
    $global:LASTEXITCODE = $State.Exit
}

try {
    foreach ($File in 'build-exe.ps1', 'build-windows-app.ps1', 'windows-native-bundle.ps1', 'windows-artifact.ps1', 'windows-rustflags.ps1', 'windows-native-entry.ps1') {
        Write-VayunTestFile (Join-Path $Fixture "scripts/$File") ([IO.File]::ReadAllText((Join-Path $Scripts $File)))
    }
    # The product version is a Windows resource, which this image does not have.
    [IO.File]::AppendAllText((Join-Path $Fixture 'scripts/windows-native-entry.ps1'), "`nfunction Assert-VayunNativeProductVersion { `$State.Calls.Add(`"version `$(`$args[0])`") }`n")
    Write-VayunTestFile (Join-Path $Fixture 'scripts/windows-native-notices.ps1') @'
function Write-VayunNativeNotices([string]$Root, [string]$OutFile, [hashtable]$RuntimeAssets) {
    if (Test-Path -LiteralPath $OutFile) { throw 'Choose a fresh notices output.' }
    [void][IO.Directory]::CreateDirectory([IO.Path]::GetDirectoryName($OutFile))
    [IO.File]::WriteAllText($OutFile, "notices for $($RuntimeAssets.Count)")
    $State.Calls.Add('notices')
}
'@
    Write-VayunTestFile (Join-Path $Fixture 'scripts/provision-windows-native-deps.ps1') '$State.Calls.Add("provision")'
    Write-VayunTestFile (Join-Path $Fixture 'scripts/build-windows-mcp.ps1') 'param([switch]$Stage) $State.Calls.Add("launcher $Stage")'
    foreach ($File in Get-ChildItem -LiteralPath (Join-Path $Root 'src-tauri') -Filter 'tauri*.conf.json') {
        Write-VayunTestFile (Join-Path $Fixture "src-tauri/$($File.Name)") ([IO.File]::ReadAllText($File.FullName))
    }
    foreach ($File in 'LICENSE', 'NOTICE', 'node_modules/@tauri-apps/cli/tauri.js', 'src-tauri/windows/installer-hooks.nsh',
        'bridge/openskydive_bridge/providers.json', 'build/THIRD_PARTY_LICENSES.txt') { Write-VayunTestFile (Join-Path $Fixture $File) "old $File" }
    foreach ($File in 'build/launcher/vayun-mcp.exe', 'build/windows-speech/lib/onnxruntime.dll', 'build/windows-speech/lib/sherpa-onnx-c-api.dll') {
        New-VayunTestImage (Join-Path $Fixture $File) 3
    }
    # What a build with the interpreter and the C# driver left in the target.
    $Old = [IO.Path]::GetFullPath((Join-Path $Fixture 'src-tauri/target/release/bridge'))
    foreach ($File in 'runtime/python.exe', 'runtime/Lib/os.py', 'openskydive_bridge/session.py', 'openskydive_bridge/__pycache__/session.cpython-312.pyc',
        'windows-driver/os_adapter/windows/.build/computer-use-driver.exe', 'windows-driver/os_adapter/windows/.build/%SystemDrive%/cache.db',
        'screen-stream-win/vayun-screen-stream.exe', 'windows-speech/lib/old.dll', 'openskydive_bridge/providers.json',
        'openskydive_bridge/vayun_speech.dll', 'openskydive_bridge/vayun_vision.dll') {
        Write-VayunTestFile (Join-Path $Old $File) "old $File"
    }

    [Console]::OutputEncoding = [Text.Encoding]::ASCII
    $State.Respell = $true
    $Output = @(& (Join-Path $Fixture 'scripts/build-exe.ps1') 6>&1) -join "`n"
    $State.Respell = $false
    if ("$($State.Encodings)" -cne 'utf-8' -or [Console]::OutputEncoding.WebName -cne 'us-ascii') {
        throw 'Cargo messages were not read as UTF-8, or the console encoding was not restored.'
    }
    $Calls = $State.Calls -join "`n"
    if ($Output -notmatch 'Installer: .*Vayun_0\.3\.0_x64-setup\.exe' -or $Output -notmatch 'Finished frontend' -or $Output -match 'compiler-artifact') {
        throw "Unexpected build output: $Output"
    }
    $At = -1
    foreach ($Step in 'provision', '--features tauri/custom-protocol,mcp-launcher', 'notices', 'launcher True', 'tauri.js build --no-bundle', 'tauri.js bundle --bundles nsis', 'version 0.3.0') {
        $Next = $Calls.IndexOf($Step, $At + 1, [StringComparison]::Ordinal)
        if ($Next -lt 0) { throw "Missing or misplaced step: $Step" }
        $At = $Next
    }
    if ($Calls -notmatch 'tauri\.js build (?!.*--features)[^\n]* -- --config [^\n]*native-release\.toml' -or
        $Calls -match '(?m)^npm|^cargo build|python|native-runtime|tauri\.(runtime|driver-win|screen-stream-win|speech-win|vision-win)\.conf') {
        throw "Unexpected build commands: $Calls"
    }
    if ([IO.File]::ReadAllText((Join-Path $Fixture 'build/THIRD_PARTY_LICENSES.txt')) -cne 'notices for 2') { throw 'The notices were not replaced.' }
    $Left = @(Get-ChildItem -LiteralPath $Old -Recurse -File -Force | ForEach-Object { $_.FullName.Substring($Old.Length + 1).Replace('\', '/') } | Sort-Object)
    $Shipped = @('openskydive_bridge/providers.json', 'windows-speech/lib/onnxruntime.dll', 'windows-speech/lib/sherpa-onnx-c-api.dll')
    if (Compare-Object $Shipped $Left -CaseSensitive) { throw "Files of an earlier build remain: $Left" }
    $Retired = @(Get-ChildItem -LiteralPath (Join-Path $Fixture 'build/retired') -Recurse -File -Force)
    if ($Retired.Count -ne 10 -or !($Retired.Name -ceq 'cache.db') -or $Output -notmatch 'Moved 8 entries of earlier builds') {
        throw 'An earlier build was not set aside as a whole.'
    }
    foreach ($File in $Retired) { if ([IO.File]::ReadAllText($File.FullName) -notlike 'old *') { throw 'A retired file changed.' } }

    $App = Join-Path $Fixture 'scripts/build-windows-app.ps1'
    $Setup = Join-Path $Fixture 'scripts/build-exe.ps1'
    & $App | Out-Null
    & $App -Package | Out-Null
    if (@(Get-ChildItem -LiteralPath (Join-Path $Fixture 'build/retired')).Count -ne 1) { throw 'A clean target was moved.' }
    $Reason = 'Expected a release build of the app without Cargo features.'
    foreach ($Features in @('default', 'mcp-launcher', 'mcp-profiler'), @('default', 'portable-demo')) {
        $State.Features = $Features
        Assert-VayunRefusal { & $App } $Reason
        Assert-VayunRefusal { & $Setup } $Reason
    }
    $State.Features = @('default')
    # Cargo reports the same for an app that would start the old worker. The
    # program itself tells the two apart.
    $State.Text = 'bridge/.venv/Scripts/python.exe'
    Assert-VayunRefusal { & $App } 'The app does not hold its desktop driver: --desktop-driver'
    Assert-VayunRefusal { & $Setup } 'The app does not hold its desktop driver: --desktop-driver'
    $State.Text = "$Driver bridge/runtime/python.exe"
    Assert-VayunRefusal { & $App } 'Application refers to the retired Python or C# runtime: python.exe'
    Assert-VayunRefusal { & $Setup } 'Application refers to the retired Python or C# runtime: python.exe'
    $State.Text = $Driver
    # The installer script looks again at the program that Tauri packed.
    $State.Packed = 'another program'
    Assert-VayunRefusal { & $Setup } 'The app does not hold its desktop driver: --desktop-driver'
    $State.Packed = ''
    $Launcher = Join-Path $Fixture 'build/launcher/vayun-mcp.exe'
    New-VayunTestImage $Launcher 3 -Text 'computer-use-driver.exe'
    Assert-VayunRefusal { & $Setup } 'Application refers to the retired Python or C# runtime: computer-use-driver'
    New-VayunTestImage $Launcher 3
    $State.Protocol = @()
    Assert-VayunRefusal { & $App } 'Cargo did not report a release build of the app with its pages.'
    $State.Protocol = @('custom-protocol')
    $State.Exit = 1
    Assert-VayunRefusal { & $App } 'Windows release build failed.'
    $State.Exit = 0
    $State.Managed = $true
    Assert-VayunRefusal { & $App } 'A managed .NET image cannot be packaged.'
    $State.Managed = $false
    $State.Skip = 'bridge/openskydive_bridge/providers.json'
    Write-VayunTestFile (Join-Path $Old 'openskydive_bridge/providers.json') 'stale'
    Assert-VayunRefusal { & $App } 'Missing or stale Windows resource: bridge/openskydive_bridge/providers.json'
    $State.Skip = 'bridge/windows-speech/lib/onnxruntime.dll'
    Write-VayunTestFile (Join-Path $Old 'windows-speech/lib/onnxruntime.dll') 'stale'
    Assert-VayunRefusal { & $Setup } 'Missing or stale Windows resource: bridge/windows-speech/lib/onnxruntime.dll'
    $State.Skip = ''
    $State.Extra = @('File /a "/oname=bridge\runtime\python.exe" "C:\old\python.exe"')
    Assert-VayunRefusal { & $Setup } 'Unverified installer source or destination.'
    $State.Extra = @()
    New-VayunTestImage (Join-Path $Fixture 'build/windows-speech/lib/onnxruntime.dll') 3 -Managed
    Assert-VayunRefusal { & $Setup } 'A managed .NET image cannot be packaged.'
    New-VayunTestImage (Join-Path $Fixture 'build/windows-speech/lib/onnxruntime.dll') 3
    # An installer left from an earlier run is never reported as this one.
    $State.Setup = $false
    [IO.File]::SetLastWriteTimeUtc((Join-Path $Fixture 'src-tauri/target/release/bundle/nsis/Vayun_0.3.0_x64-setup.exe'), [DateTime]::UtcNow.AddHours(-1))
    Assert-VayunRefusal { & $Setup } 'Tauri reported success without a new installer.'
    $State.Setup = $true

    # A configuration that maps anything else stops before the first compiler.
    $Overlay = Join-Path $Fixture 'src-tauri/tauri.windows.conf.json'
    $Good = [IO.File]::ReadAllText($Overlay)
    foreach ($Bad in '{"bundle":{"resources":{}}}',
        '{"bundle":{"resources":{"../bridge/openskydive_bridge/*.py":null,"../bridge/a.py":"bridge/openskydive_bridge/a.py"}}}',
        '{"bundle":{"resources":{"../bridge/openskydive_bridge/*.py":null,"../build/x":"bridge/windows-driver/x"}}}',
        '{"bundle":{"resources":{"../bridge/openskydive_bridge/*.py":null,"../build/speech/release/vayun_speech.dll":"bridge/openskydive_bridge/vayun_speech.dll"}}}') {
        [IO.File]::WriteAllText($Overlay, $Bad)
        $State.Calls.Clear()
        Assert-VayunRefusal { & $Setup } 'Unexpected Windows resource'
        Assert-VayunRefusal { & $App } 'Unexpected Windows resource'
        if ($State.Calls.Count) { throw 'A bad resource map reached a build step.' }
    }
    [IO.File]::WriteAllText($Overlay, '{"bundle":{"resources":{"../bridge/openskydive_bridge/*.py":null,"../bridge/openskydive_bridge/providers.json":null}}}')
    Assert-VayunRefusal { & $App } 'Incomplete Windows resource configuration.'
    [IO.File]::WriteAllText($Overlay, '{"bundle":{"resources":["../bridge/openskydive_bridge/*.py"]}}')
    Assert-VayunRefusal { & $App } 'Expected a resource map in tauri.windows.conf.json.'
    [IO.File]::WriteAllText($Overlay, $Good)

    # Links are reported, never followed or moved.
    $Outside = Join-Path $Fixture 'outside'
    Write-VayunTestFile (Join-Path $Outside 'keep.txt') 'keep'
    $Link = Join-Path $Old 'runtime'
    New-Item -ItemType $(if ($Slash -eq '\') { 'Junction' } else { 'SymbolicLink' }) -Path $Link -Target $Outside | Out-Null
    Assert-VayunRefusal { & $App } 'Refusing to move a redirected build resource: runtime'
    [IO.Directory]::Delete($Link, $false)
    if ([IO.File]::ReadAllText((Join-Path $Outside 'keep.txt')) -cne 'keep') { throw 'A linked file changed.' }
} finally {
    [Console]::OutputEncoding = $EncodingBefore
    Set-Location -LiteralPath $Before
    $Item = Get-Item -LiteralPath $Fixture -Force
    if ($Item.FullName -cne [IO.Path]::Combine($Temporary, $Leaf) -or
        $Item.Attributes -band [IO.FileAttributes]::ReparsePoint) { throw 'Unexpected build fixture path.' }
    Remove-Item -LiteralPath $Item.FullName -Recurse -Force
}

# No Windows build script starts an interpreter, a package manager for one or
# a C# compiler. The retired overlays and helpers are gone from the checkout.
foreach ($File in Get-ChildItem -LiteralPath $Scripts -Filter '*.ps1') {
    $Source = [IO.File]::ReadAllText($File.FullName)
    if ($Source -match '(?i)csc\.exe|Microsoft\.NET|\bdotnet\b|(PSScriptRoot|scripts)[\\/]\w+\.py\b|bundle-runtime|setup-agent|driver-win|screen-stream-win\.conf' -or
        $Source -match '(?im)^\s*(?:&\s*)?(?:uvx?|python\d*|py|pip\d*|\$Python)\b') { throw "Retired build input in $($File.Name)" }
}
# People start the standard build from Windows PowerShell 5.1 as well. It reads
# a script without a byte order mark in the code page of the system, removes
# double quotes inside an argument and lacks the names below.
foreach ($Name in 'build-exe.ps1', 'build-windows-app.ps1', 'build-windows-mcp.ps1', 'provision-windows-native-deps.ps1', 'windows-speech-wheel.ps1',
    'windows-native-bundle.ps1', 'windows-artifact.ps1', 'windows-rustflags.ps1', 'windows-native-entry.ps1', 'windows-native-notices.ps1',
    'windows-native-library-notices.ps1') {
    $Source = [IO.File]::ReadAllText((Join-Path $Scripts $Name))
    if ($Source -cmatch '[^\x00-\x7f]') { throw "Letters outside ASCII in $Name" }
    # The notices have one branch for each version.
    $Source = ($Source -replace '(?m)^\s*#.*$', '').Replace('ConvertFrom-Json -InputObject $Text -AsHashtable -NoEnumerate', '')
    $Commands = [Management.Automation.Language.Parser]::ParseInput($Source, [ref]$null, [ref]$null).FindAll(
        { $args[0] -is [Management.Automation.Language.CommandAst] -and $args[0].GetCommandName() -in 'cargo', 'node', 'npm' }, $true)
    foreach ($Command in $Commands) {
        if ("$($Command.CommandElements.Value)".Contains('"')) { throw "An argument loses its double quotes in $Name" }
    }
    if ($Source -match '-AsHashtable|-NoEnumerate|-AsByteStream|-Parallel|\$Is(Windows|Linux|MacOS)\b|\?\?|\?\.|&&|\|\||::(GetRelativePath|IsPathFullyQualified|HashData|ToHexString)\b' -or
        $Source -match '\[IO\.File\]::Move\([^\n]*\$true\)|\[IO\.Path\]::GetFullPath\(\$\w+, ') { throw "Not for Windows PowerShell 5.1: $Name" }
}
Write-Output 'Standard Windows build checks passed.'
