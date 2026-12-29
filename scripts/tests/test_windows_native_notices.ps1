# Offline fixture only. The metadata function is replaced before the first
# notice request, including all failure cases. Never run a build or a binary.
$ErrorActionPreference = 'Stop'
$Scripts = Split-Path -Parent $PSScriptRoot
. (Join-Path $Scripts 'windows-native-notices.ps1')
$MetadataCommand = (Get-Command -Name Get-VayunCargoNoticeMetadata -CommandType Function).Definition
if (!$MetadataCommand.Contains('metadata --format-version 1 --locked --offline --filter-platform x86_64-pc-windows-msvc --manifest-path src-tauri/Cargo.toml')) {
    throw 'Not the offline Windows dependency graph.'
}
if (!$MetadataCommand.Contains("' --features tauri/custom-protocol,mcp-launcher'")) {
    throw 'The metadata request does not cover the app and its launcher.'
}

$Temporary = [IO.Path]::GetFullPath([IO.Path]::GetTempPath())
$Leaf = 'vayun-notices-' + [guid]::NewGuid().ToString('N')
$FixtureRoot = [IO.Path]::Combine($Temporary, $Leaf)
$Count = @{ Metadata = 0; Native = 0 }
function Get-VayunCargoNoticeMetadata([string]$Root, [switch]$NativeRuntime) {
    if ($Root -cne $FixtureRoot) { throw 'Wrong fixture.' }
    $Count.Metadata++
    if ($NativeRuntime) { $Count.Native++ }
    return $FakeGraph
}

function Set-VayunNoticeFixture([string]$Name, [string]$Text) {
    $File = [IO.Path]::GetFullPath([IO.Path]::Combine($FixtureRoot, $Name))
    [void][IO.Directory]::CreateDirectory([IO.Path]::GetDirectoryName($File))
    [IO.File]::WriteAllText($File, $Text, [Text.UTF8Encoding]::new($false, $true))
}

function Assert-VayunNoticeFailure([string[]]$Expected) {
    $FailedOutput = Join-Path $FixtureRoot 'rejected/THIRD_PARTY_LICENSES.txt'
    try {
        Write-VayunNativeNotices -Root $FixtureRoot -OutFile $FailedOutput
    } catch {
        foreach ($Message in $Expected) {
            if (!$_.Exception.Message.Contains($Message)) { throw }
        }
        if ([IO.File]::Exists($FailedOutput)) { throw 'A rejected package wrote notices.' }
        return
    }
    throw 'Bad dependency or licence information was accepted.'
}

if ([IO.Directory]::Exists($FixtureRoot)) { throw 'Expected an unused test fixture.' }
[void][IO.Directory]::CreateDirectory($FixtureRoot)
try {
    $FakeGraph = ConvertFrom-VayunNoticeJson @'
{
  "workspace_members":["desktop"],
  "packages":[
    {"id":"desktop"},
    {"id":"normal","name":"zlib","version":"1.1","license":"Zlib","authors":[]},
    {"id":"declared","name":"custom","version":"1.0","license_file":"legal/terms.txt","authors":[]},
    {"id":"fallback","name":"alpha","version":"1.2","authors":["A","B"]}
  ],
  "resolve":{"nodes":[
    {"id":"desktop","deps":[
      {"pkg":"normal","dep_kinds":[{"kind":"dev"},{"kind":null}]},
      {"pkg":"builder","dep_kinds":[{"kind":"build"}]},
      {"pkg":"tests","dep_kinds":[{"kind":"dev"}]}
    ]},
    {"id":"normal","deps":[
      {"pkg":"declared","dep_kinds":[{"kind":null}]},
      {"pkg":"fallback","dep_kinds":[{"kind":null}]}
    ]},
    {"id":"fallback","deps":[{"pkg":"normal","dep_kinds":[{"kind":null}]}]},
    {"id":"declared","deps":[]}
  ]}
}
'@
    foreach ($Crate in $FakeGraph['packages']) {
        $Folder = if ($Crate['id'] -ceq 'desktop') { 'src-tauri' } else { $Crate['id'] }
        $Crate['manifest_path'] = [IO.Path]::GetFullPath([IO.Path]::Combine($FixtureRoot, $Folder, 'Cargo.toml'))
        Set-VayunNoticeFixture "$Folder/Cargo.toml" '[package]'
    }
    Set-VayunNoticeFixture 'src-tauri/Cargo.lock' 'version = 3'
    Set-VayunNoticeFixture 'normal/LICENCE' "  Z terms`r`nnext line`n"
    Set-VayunNoticeFixture 'normal/NOTICE' 'Z notice'
    Set-VayunNoticeFixture 'declared/legal/terms.txt' 'Custom terms'
    Set-VayunNoticeFixture 'scripts/license-texts/MIT.txt' 'Standard MIT'
    Set-VayunNoticeFixture 'scripts/license-texts/Apache-2.0.txt' 'Standard Apache'
    $GoodOverrides = '{"cargo":{"alpha 1.2":"MIT WITH Test-exception OR Apache-2.0"},"npm":{"@scope/lib 2":"MIT"}}'
    Set-VayunNoticeFixture 'scripts/license-overrides.json' $GoodOverrides
    $Attribution = '[{"name":"Sample","source":"https://example.org/sample","license":"MIT","copyright":"\u00a9 Team","what":"examples","files":["src/sample.rs"]}]'
    Set-VayunNoticeFixture 'scripts/adapted-code.json' $Attribution
    Set-VayunNoticeFixture 'src/sample.rs' '// example.org/sample'
    Set-VayunNoticeFixture 'package.json' '{"name":"test","version":"1","dependencies":{"@scope/lib":"2"}}'
    $GoodLock = @'
{"packages":{
  "":{"name":"test","version":"1","dependencies":{"@scope/lib":"2"}},
  "node_modules/@scope/lib":{"version":"2","dependencies":{"nested":"1","hoisted":"1"}},
  "node_modules/@scope/lib/node_modules/nested":{"version":"1"},
  "node_modules/hoisted":{"version":"1"},
  "node_modules/dev-uninstalled":{"dev":true}
}}
'@
    Set-VayunNoticeFixture 'package-lock.json' $GoodLock
    Set-VayunNoticeFixture 'node_modules/@scope/lib/package.json' '{"name":"@scope/lib","version":"2","author":{"name":"Owner"},"dependencies":{"nested":"1","hoisted":"1"}}'
    Set-VayunNoticeFixture 'node_modules/@scope/lib/LICENSE.spdx' 'Not licence text'
    Set-VayunNoticeFixture 'node_modules/@scope/lib/node_modules/nested/package.json' '{"name":"nested","version":"1","license":"MIT","author":"User"}'
    Set-VayunNoticeFixture 'node_modules/hoisted/package.json' '{"name":"hoisted","version":"1","license":"BSD"}'
    Set-VayunNoticeFixture 'node_modules/hoisted/COPYING' 'Hoisted terms'

    $Destination = Join-Path $FixtureRoot 'stage/THIRD_PARTY_LICENSES.txt'
    Write-VayunNativeNotices -Root $FixtureRoot -OutFile $Destination
    $Bytes = [IO.File]::ReadAllBytes($Destination)
    $Notice = [Text.UTF8Encoding]::new($false, $true).GetString($Bytes).Replace("`r`n", "`n")
    if (!$Notice.StartsWith("Third-party software in Vayun`n") -or !$Notice.EndsWith("Standard MIT`n") -or
        $Count.Metadata -ne 1 -or $Notice -match 'dev-uninstalled|Not licence text|Python packages|desktop' -or
        [regex]::Matches($Notice, 'Standard MIT').Count -ne 1) { throw 'Wrong notice format or contents.' }
    $At = -1
    foreach ($Part in @(
        'Rust crates linked into the app (3)', 'alpha 1.2 (MIT WITH Test-exception OR Apache-2.0)',
        'Copyright: A, B', 'custom 1.0 (see legal/terms.txt)', "terms.txt:`n`nCustom terms",
        'zlib 1.1 (Zlib)', "LICENCE:`n`nZ terms`nnext line", "NOTICE:`n`nZ notice",
        "npm packages bundled into the app's interface (3)", '@scope/lib 2 (MIT)', 'Copyright: Owner',
        'hoisted 1 (BSD)', "COPYING:`n`nHoisted terms", 'nested 1 (MIT)', 'Copyright: User',
        "Code adapted into Vayun's own files (1)", 'Sample (MIT)', 'Source: https://example.org/sample',
        "Copyright: $([char]169) Team", 'Adapted: examples', 'In: src/sample.rs',
        "Standard licence texts`n", "Apache-2.0`n`nStandard Apache", "MIT`n`nStandard MIT"
    )) {
        $Next = $Notice.IndexOf($Part, $At + 1, [StringComparison]::Ordinal)
        if ($Next -lt 0) { throw "Missing or unordered notice: $Part" }
        $At = $Next
    }
    try {
        Write-VayunNativeNotices -Root $FixtureRoot -OutFile $Destination
        throw 'Existing output accepted.'
    } catch {
        if ($_.Exception.Message -cne 'Choose a fresh notices output.') { throw }
    }
    if ($Count.Metadata -ne 1 -or [IO.File]::ReadAllText($Destination).Replace("`r`n", "`n") -cne $Notice) {
        throw 'An existing notice was touched.'
    }

    if ($Count.Native) { throw 'The Demo selected the runtime graph.' }
    $RuntimeFile = Join-Path $FixtureRoot 'native/THIRD_PARTY_LICENSES.txt'
    try {
        Write-VayunNativeNotices -Root $FixtureRoot -OutFile $RuntimeFile -RuntimeAssets @{}
        throw 'The default Cargo graph was used for the native runtime.'
    } catch {
        if ($_.Exception.Message -cne 'Missing the MCP launcher in the Cargo notice graph.') { throw }
    }
    if ($Count.Native -ne 1 -or [IO.File]::Exists($RuntimeFile)) { throw 'Incorrect native graph selection.' }

    # The crates of the agent and the voice, linked one after the other. The
    # graph is refused until the last of them is a normal dependency.
    $RuntimeGraph = ConvertFrom-VayunNoticeJson (@{
        workspace_members = @('desktop')
        packages = @(@{ id = 'desktop'; manifest_path = $FakeGraph['packages'][0]['manifest_path'] })
        resolve = @{ nodes = @(@{ id = 'desktop'; features = @('mcp-launcher'); deps = @() }) }
    } | ConvertTo-Json -Depth 6)
    $OldGraph = $FakeGraph
    $FakeGraph = $RuntimeGraph
    $Deps = @()
    foreach ($Name in 'vayun-realtime', 'vayun-speech', 'vayun-vision', 'vayun-voice-session') {
        try {
            [void]@(Get-VayunRustNoticePackages $FixtureRoot @{} -NativeRuntime)
            throw 'A notice graph without the native crates was accepted.'
        } catch {
            if ($_.Exception.Message -cne "Missing $Name in the Cargo notice graph.") { throw }
        }
        Set-VayunNoticeFixture "$Name/Cargo.toml" '[package]'
        $RuntimeGraph['packages'] += @{ id = $Name; name = $Name; version = '0.1.0'
            license = 'MIT'; authors = @(); manifest_path = [IO.Path]::Combine($FixtureRoot, $Name, 'Cargo.toml') }
        $RuntimeGraph['resolve']['nodes'] += @{ id = $Name; deps = @() }
        # A crate that only the tests need brings nothing into the app.
        $RuntimeGraph['resolve']['nodes'][0]['deps'] = @($Deps + @{ pkg = $Name; dep_kinds = @(@{ kind = 'dev' }) })
        try {
            [void]@(Get-VayunRustNoticePackages $FixtureRoot @{} -NativeRuntime)
            throw 'A test dependency was taken for a linked crate.'
        } catch {
            if ($_.Exception.Message -cne "Missing $Name in the Cargo notice graph.") { throw }
        }
        $Deps += @{ pkg = $Name; dep_kinds = @(@{ kind = $null }) }
        $RuntimeGraph['resolve']['nodes'][0]['deps'] = $Deps
    }
    $Linked = @(Get-VayunRustNoticePackages $FixtureRoot @{} -NativeRuntime)
    if ($Count.Native -ne 10 -or $Linked.Count -ne 4) { throw 'The runtime graph was not read.' }
    $FakeGraph = $OldGraph

    Set-VayunNoticeFixture 'scripts/license-overrides.json' '{"cargo":{"alpha 1.3":"MIT"},"npm":{}}'
    Assert-VayunNoticeFailure @('alpha 1.2: no licence identifier', '@scope/lib 2: no licence identifier')
    Set-VayunNoticeFixture 'scripts/license-overrides.json' ($GoodOverrides.Replace('MIT WITH Test-exception', 'Unknown'))
    Assert-VayunNoticeFailure 'alpha 1.2: no licence file and no standard text for Unknown'
    Set-VayunNoticeFixture 'scripts/license-overrides.json' $GoodOverrides
    Set-VayunNoticeFixture 'src/sample.rs' '// no attribution'
    Assert-VayunNoticeFailure 'does not name https://example.org/sample'
    Set-VayunNoticeFixture 'scripts/adapted-code.json' ($Attribution.Replace('src/sample.rs', '../outside.rs'))
    Assert-VayunNoticeFailure 'does not exist'
    Set-VayunNoticeFixture 'scripts/adapted-code.json' '[]'
    Set-VayunNoticeFixture 'package-lock.json' ($GoodLock.Replace('"version":"2"', '"version":"3"'))
    Assert-VayunNoticeFailure 'does not match package-lock.json'
    Set-VayunNoticeFixture 'package-lock.json' ($GoodLock.Replace('node_modules/hoisted', 'node_modules/missing'))
    Set-VayunNoticeFixture 'node_modules/missing/package.json' '{"name":"missing","version":"1","license":"MIT"}'
    Assert-VayunNoticeFailure 'Missing npm dependency: hoisted'
    Set-VayunNoticeFixture 'package-lock.json' $GoodLock
    $FakeGraph['resolve']['nodes'][0]['deps'][0]['pkg'] = 'absent'
    Assert-VayunNoticeFailure 'Incomplete Cargo dependency graph for absent'
} finally {
    $Actual = [IO.Path]::GetFullPath((Get-Item -LiteralPath $FixtureRoot -Force).FullName)
    if ($Actual -cne [IO.Path]::Combine($Temporary, $Leaf) -or $Leaf -cnotmatch '^vayun-notices-[a-f0-9]{32}$') {
        throw 'Unexpected notices fixture location.'
    }
    Remove-Item -LiteralPath $Actual -Recurse -Force
}
Write-Output 'Offline Windows native notice checks passed.'
