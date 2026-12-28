# Offline Windows development package. Run inside the Windows resource guard.
# Use the reviewed dist, staged launcher, speech, vision and driver inputs.
# -BuildInputs refreshes the first-party build outputs with local tools.
# No installer. The optional release cache is exclusive for the duration.
[CmdletBinding()]
param(
    [ValidatePattern('\Anative-runtime(?:-[0-9]{1,6})?\z')]
    [string]$Name = 'native-runtime',
    [ValidatePattern('\Anative-deps-[0-9]{1,6}\z')]
    [string]$DepsName,
    [switch]$UseReleaseCache,
    [switch]$BuildInputs,
    [switch]$AuditOnly
)
$ErrorActionPreference = 'Stop'
if ($env:OS -ne 'Windows_NT' -or ![Environment]::Is64BitProcess) { throw 'Requires x64 Windows.' }
if ($BuildInputs -and (!$DepsName -or $UseReleaseCache -or $AuditOnly)) {
    throw 'Building inputs requires an isolated fresh stage and reviewed -DepsName.'
}
$Root = [IO.Path]::GetFullPath((Split-Path -Parent $PSScriptRoot))
$Build = Join-Path $Root 'build'
$Deps = if ($DepsName) { Join-Path $Build $DepsName } else { $Build }
$Output = Join-Path $Build $Name
$Work = Join-Path $Build "$Name-work"
$Stage = Join-Path $Work 'stage'
$Receipt = Join-Path $Work 'native.sha256'
$Notices = Join-Path $Work 'THIRD_PARTY_LICENSES.txt'
$NoticeReceipt = Join-Path $Work 'native-notices.sha256'
$Target = if ($UseReleaseCache) { Join-Path $Root 'src-tauri/target' } else { Join-Path $Build 'native-runtime-cargo' }
$Release = Join-Path $Target 'release'
$Desktop = Join-Path $Release 'vayun.exe'
$Overlay = Join-Path $Root 'src-tauri/tauri.native-runtime.conf.json'
. "$PSScriptRoot\windows-artifact.ps1"
. "$PSScriptRoot\windows-native-notices.ps1"
. "$PSScriptRoot\windows-native-entry.ps1"

# Keep destinations and inputs literal. Never copy a release directory, a
# wildcard or an entry from a generated driver manifest.
$Resources = [ordered]@{
    'LICENSE' = 'LICENSE'
    'NOTICE' = 'NOTICE'
    'THIRD_PARTY_LICENSES.txt' = 'build/THIRD_PARTY_LICENSES.txt'
    'vayun-mcp.exe' = 'build/launcher/vayun-mcp.exe'
    'bridge/openskydive_bridge/providers.json' = 'bridge/openskydive_bridge/providers.json'
    'bridge/openskydive_bridge/vayun_speech.dll' = 'build/speech/release/vayun_speech.dll'
    'bridge/openskydive_bridge/vayun_vision.dll' = 'build/vision/release/vayun_vision.dll'
    'bridge/windows-speech/lib/onnxruntime.dll' = 'build/windows-speech/lib/onnxruntime.dll'
    'bridge/windows-speech/lib/sherpa-onnx-c-api.dll' = 'build/windows-speech/lib/sherpa-onnx-c-api.dll'
    'bridge/screen-stream-win/vayun-screen-stream.exe' = 'build/native/screen-stream-win/vayun-screen-stream.exe'
    'bridge/windows-driver/backend.json' = 'build/windows-driver/backend.json'
    'bridge/windows-driver/manifest.json' = 'build/windows-driver/manifest.json'
    'bridge/windows-driver/os_adapter/windows/.build/Interop.NativeUIA.dll' = 'build/windows-driver/os_adapter/windows/.build/Interop.NativeUIA.dll'
    'bridge/windows-driver/os_adapter/windows/.build/computer-use-capture.exe' = 'build/windows-driver/os_adapter/windows/.build/computer-use-capture.exe'
    'bridge/windows-driver/os_adapter/windows/.build/computer-use-child-session.exe' = 'build/windows-driver/os_adapter/windows/.build/computer-use-child-session.exe'
    'bridge/windows-driver/os_adapter/windows/.build/computer-use-driver.exe' = 'build/windows-driver/os_adapter/windows/.build/computer-use-driver.exe'
}

function Assert-VayunPlainPath([string]$Path, [switch]$Directory, [switch]$CargoFile) {
    $Full = [IO.Path]::GetFullPath($Path)
    if (!$Full.StartsWith("$Root\", [StringComparison]::OrdinalIgnoreCase)) { throw 'Expected a checkout path.' }
    $At = $Root
    foreach ($Part in $Full.Substring($Root.Length + 1).Split('\')) {
        $At = Join-Path $At $Part
        $Item = Get-Item -LiteralPath $At -Force
        if ($Item.Attributes -band [IO.FileAttributes]::ReparsePoint) { throw 'Redirected path in native build.' }
        if ($Item.PSIsContainer -ne ($At -ne $Full -or $Directory.IsPresent)) { throw 'Unexpected path type.' }
        # Cargo can hard-link final artifacts to its own deps directory.
        # Copies in the finished package must always be independent.
        if (!$Item.PSIsContainer -and !$CargoFile -and $Item.LinkType) { throw 'Linked resource in native build.' }
    }
}

function Get-VayunDigest([string]$Path, [switch]$CargoFile) {
    Assert-VayunPlainPath $Path -CargoFile:$CargoFile
    $Length = (Get-Item -LiteralPath $Path -Force).Length
    if ($Length -le 0 -or $Length -gt 64MB) { throw 'Unexpected native file size.' }
    return (Get-FileHash -LiteralPath $Path -Algorithm SHA256).Hash
}

function Assert-VayunLibraries($Hashes) {
    if ($Hashes['bridge/windows-speech/lib/onnxruntime.dll'] -ne '7f66f939a881baf4f46a2216496798edf4a1429878b646d12674aa62f27d8a25' -or
        $Hashes['bridge/windows-speech/lib/sherpa-onnx-c-api.dll'] -ne 'ed3560d8abd22766f97c873c00e51701fa92be2a2b9a20646e21a8cde681fb6a') {
        throw 'The pinned native speech libraries changed.'
    }
    if ($Hashes['bridge/windows-driver/manifest.json'] -ne '8bbd582b1c9f7fac3af8e4daa5f7b75c3b3786060c23fa48a80d8c09a80b7211') {
        throw 'The driver manifest differs from the reviewed native dependency set.'
    }
    $Driver = Join-Path $Deps 'windows-driver'
    $Backend = Get-Content -LiteralPath (Join-Path $Driver 'backend.json') -Raw | ConvertFrom-Json
    $Manifest = Get-Content -LiteralPath (Join-Path $Driver 'manifest.json') -Raw | ConvertFrom-Json
    if ($Backend.format -ne 1 -or $Backend.protocol -ne 6 -or $Backend.target -cne 'windows-x86_64' -or
        @($Backend.files.PSObject.Properties).Count -ne 4 -or @($Manifest.PSObject.Properties).Count -ne 5) {
        throw 'Unexpected Windows driver protocol or inventory.'
    }
    $Prefix = 'bridge/windows-driver/'
    foreach ($File in $Resources.Keys) {
        if (!$File.StartsWith($Prefix) -or $File -eq 'bridge/windows-driver/manifest.json') { continue }
        $Key = $File.Substring($Prefix.Length)
        if ($Manifest.$Key -ne $Hashes[$File] -or ($Key -ne 'backend.json' -and $Backend.files.$Key.sha256 -ne $Hashes[$File])) {
            throw 'Windows driver fingerprint mismatch.'
        }
    }
}

function Assert-VayunInventory([string]$Folder, $Hashes) {
    Assert-VayunPlainPath $Folder -Directory
    $Directories = @{}
    $Files = @()
    foreach ($Key in $Hashes.Keys) {
        $File = [IO.Path]::GetFullPath((Join-Path $Folder $Key))
        if (!$File.StartsWith("$Folder\", [StringComparison]::Ordinal)) { throw 'Invalid package destination.' }
        if ((Get-VayunDigest $File) -cne $Hashes[$Key]) { throw "Stale or altered native asset $Key" }
        $Files += $File
        $Dir = [IO.Path]::GetDirectoryName($File)
        while ($Dir -ne $Folder) {
            $Directories[$Dir] = $true
            $Dir = [IO.Path]::GetDirectoryName($Dir)
        }
    }
    foreach ($Dir in @($Folder) + @($Directories.Keys)) {
        foreach ($Entry in Get-ChildItem -Force -LiteralPath $Dir) {
            if ($Entry.FullName -cnotin $Files -and $Entry.FullName -cnotin $Directories.Keys) {
                throw 'Unexpected file or directory in native package.'
            }
        }
    }
    Assert-VayunExecutable (Join-Path $Folder 'vayun.exe')
    Assert-VayunExecutable (Join-Path $Folder 'vayun-mcp.exe')
    $Info = [Diagnostics.FileVersionInfo]::GetVersionInfo((Join-Path $Folder 'vayun.exe'))
    Assert-VayunNativeProductVersion $AppVersion $Info.ProductVersion
}

# A release cache can include a large interpreter tree. Only the bridge
# entries addressable by the two automatic Tauri maps need a fingerprint.
function Get-VayunBridgeSnapshot {
    $Folder = Join-Path $Release 'bridge/openskydive_bridge'
    Assert-VayunPlainPath $Folder -Directory
    foreach ($Entry in Get-ChildItem -Force -LiteralPath $Folder | Sort-Object Name) {
        $Digest = Get-VayunDigest $Entry.FullName
        "$($Entry.Name) $Digest $($Entry.LastWriteTimeUtc.Ticks)"
    }
}

function Invoke-VayunNativeCargo {
    Assert-VayunPlainPath $Overlay
    $ConfigText = Get-VayunIsolatedConfig $Overlay
    $FlagsBefore = $env:CARGO_ENCODED_RUSTFLAGS
    $ConfigBefore = $env:TAURI_CONFIG
    Push-Location -LiteralPath $Root
    try {
        . "$PSScriptRoot\windows-rustflags.ps1"
        $env:CARGO_ENCODED_RUSTFLAGS = Get-VayunWindowsRustFlags
        $env:TAURI_CONFIG = $ConfigText
        $Found = 0
        $Embedded = $false
        $Options = @('--features', 'native-runtime,tauri/custom-protocol', '--config', 'src-tauri/native-release.toml',
                     '--target-dir', $Target, '--message-format=json-render-diagnostics')
        cargo build --offline --locked --release --jobs 1 --manifest-path src-tauri/Cargo.toml --bin vayun @Options | ForEach-Object {
            if ($_ -match '"reason":"compiler-artifact"' -and $_ -match '"name":"(vayun|tauri)"') {
                $Artifact = $_ | ConvertFrom-Json
                if ($Artifact.target.name -ceq 'tauri' -and 'custom-protocol' -cin $Artifact.features) {
                    $Embedded = $true
                }
                if ($Artifact.target.name -ceq 'vayun' -and 'bin' -cin $Artifact.target.kind) {
                    if ($Artifact.executable -ne $Desktop -or $Artifact.profile.test -ne $false -or
                        'native-runtime' -cnotin $Artifact.features -or 'native-drive' -cnotin $Artifact.features -or
                        'mcp-profiler' -cin $Artifact.features -or 'portable-demo' -cin $Artifact.features) {
                        throw 'Unexpected Cargo artifact profile.'
                    }
                    $Found++
                }
            }
        }
        if ($LASTEXITCODE -or $Found -ne 1 -or !$Embedded) { throw 'No validated native runtime desktop build.' }
    } finally {
        $env:TAURI_CONFIG = $ConfigBefore
        $env:CARGO_ENCODED_RUSTFLAGS = $FlagsBefore
        Pop-Location
    }
}

function New-VayunDesktop {
    $Saved = @{}
    if ($UseReleaseCache) {
        $BridgeBefore = @(Get-VayunBridgeSnapshot)
        foreach ($File in 'vayun.exe','vayun.d','vayun.pdb','LICENSE','NOTICE','THIRD_PARTY_LICENSES.txt') {
            $Live = Join-Path $Release $File
            $Saved[$File] = Get-VayunDigest $Live -CargoFile
            $Backup = Join-Path $Work "$File.before"
            [IO.File]::Copy($Live, $Backup)
            if ((Get-VayunDigest $Backup) -cne $Saved[$File]) { throw 'Could not preserve the prior release.' }
        }
    }
    try {
        Invoke-VayunNativeCargo
        $Digest = Get-VayunDigest $Desktop -CargoFile
        if ($UseReleaseCache -and $Saved['vayun.exe'] -eq $Digest) { throw 'Native runtime matches the prior executable.' }
        [IO.File]::Copy($Desktop, (Join-Path $Stage 'vayun.exe'))
    } finally {
        # Never write through a Cargo hard link. Preserve changed artifacts
        # alongside the snapshots, outside both the package and release.
        $Failures = @()
        foreach ($File in $Saved.Keys) {
            try {
                $Live = Join-Path $Release $File
                $Backup = Join-Path $Work "$File.before"
                if (!(Test-Path -LiteralPath $Live)) {
                    [IO.File]::Move($Backup, $Live)
                } else {
                    Assert-VayunPlainPath $Live -CargoFile
                    if ((Get-FileHash -LiteralPath $Live -Algorithm SHA256).Hash -cne $Saved[$File]) {
                        [IO.File]::Replace($Backup, $Live, (Join-Path $Work "$File.compiled"))
                    }
                }
                if ((Get-VayunDigest $Live -CargoFile) -cne $Saved[$File]) { throw 'Changed baseline.' }
            } catch {
                $Failures += $File
            }
        }
        if ($Failures.Count) { throw "Check preserved release snapshots in $Name-work for $($Failures -join ', ')." }
        if ($UseReleaseCache -and (Compare-Object $BridgeBefore @(Get-VayunBridgeSnapshot) -CaseSensitive)) {
            throw 'The previous Windows bridge changed during the build.'
        }
    }
    return $Digest
}

if ((Get-Item -LiteralPath $Root -Force).Attributes -band [IO.FileAttributes]::ReparsePoint) {
    throw 'Unexpected redirected checkout.'
}
Assert-VayunPlainPath $Build -Directory
if ($DepsName) {
    Assert-VayunPlainPath $Deps -Directory
    & (Join-Path $PSScriptRoot 'stage-windows-native-deps.ps1') -Name $DepsName -AuditOnly
}
$AppVersion = Get-VayunNativeVersion $Root
if (!$AuditOnly) {
    if ((Test-Path -LiteralPath $Output) -or (Test-Path -LiteralPath $Work)) {
        throw 'Choose a fresh -Name such as native-runtime-02. Earlier packages and work files are retained.'
    }
    if (Test-Path -LiteralPath $Target) { Assert-VayunPlainPath $Target -Directory }
    if (Test-Path -LiteralPath $Release) { Assert-VayunPlainPath $Release -Directory }
    if ($BuildInputs) {
        . "$PSScriptRoot\windows-native-inputs.ps1"
        Invoke-VayunNativeInputs
    }
}
$Sources = @{}
$Hashes = @{}
foreach ($Key in $Resources.Keys) {
    # Preserve the shipping destination map. The compatibility notice is
    # never an input to this build, even when reusing the release cache.
    if ($Key -ceq 'THIRD_PARTY_LICENSES.txt') {
        $Sources[$Key] = $Notices
        continue
    }
    # The optional dependency set provides only the eight pinned files.
    $Relative = $Resources[$Key]
    $Source = if ($Relative.StartsWith('build/windows-driver/') -or $Relative.StartsWith('build/windows-speech/')) {
        Join-Path $Deps $Relative.Substring('build/'.Length)
    } else {
        Join-Path $Root $Relative
    }
    $Sources[$Key] = $Source
    $FromCargo = $Key -in @('bridge/openskydive_bridge/vayun_speech.dll','bridge/openskydive_bridge/vayun_vision.dll')
    $Hashes[$Key] = Get-VayunDigest $Source -CargoFile:$FromCargo
}
Assert-VayunLibraries $Hashes
if ($AuditOnly) {
    Assert-VayunPlainPath $Receipt
    Assert-VayunPlainPath $NoticeReceipt
    $Hashes['THIRD_PARTY_LICENSES.txt'] = Get-VayunDigest $Notices
    if ($Hashes['THIRD_PARTY_LICENSES.txt'] -cne [IO.File]::ReadAllText($NoticeReceipt).Trim()) {
        throw 'Changed native notices since packaging.'
    }
    $Hashes['vayun.exe'] = (Get-Content -LiteralPath $Receipt -Raw).Trim()
    Assert-VayunInventory $Output $Hashes
} else {
    Assert-VayunPlainPath (Join-Path $Root 'dist/index.html')
    if ((Test-Path -LiteralPath $Output) -or (Test-Path -LiteralPath $Work)) { throw 'A package path is in use.' }
    New-Item -ItemType Directory -Path $Work | Out-Null
    New-Item -ItemType Directory -Path $Stage | Out-Null
    Assert-VayunPlainPath $Work -Directory
    Write-VayunNativeNotices -Root $Root -OutFile $Notices -RuntimeAssets $Hashes
    $Hashes['THIRD_PARTY_LICENSES.txt'] = Get-VayunDigest $Notices
    $Hashes['vayun.exe'] = New-VayunDesktop
    foreach ($Key in $Resources.Keys) {
        $File = Join-Path $Stage $Key
        $Parent = [IO.Path]::GetDirectoryName($File)
        [IO.Directory]::CreateDirectory($Parent) | Out-Null
        Assert-VayunPlainPath $Parent -Directory
        [IO.File]::Copy($Sources[$Key], $File)
    }
    Assert-VayunInventory $Stage $Hashes
    [IO.File]::WriteAllText($NoticeReceipt, $Hashes['THIRD_PARTY_LICENSES.txt'], [Text.Encoding]::ASCII)
    [IO.File]::WriteAllText($Receipt, $Hashes['vayun.exe'], [Text.Encoding]::ASCII)
    [IO.Directory]::Move($Stage, $Output)
}
Write-Output "Audited $($Hashes.Count) files in build/$Name. Native runtime SHA256 $($Hashes['vayun.exe'])."
