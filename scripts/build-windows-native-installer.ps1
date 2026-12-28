# Prepare the isolated Windows qualification installer from a verified stage.
# Execute only under the Windows job guard. Never install or launch the result.
[CmdletBinding()]
param(
    [Parameter(Mandatory)][ValidatePattern('\Anative-runtime(?:-[0-9]{1,6})?\z')]
    [string]$Name,
    [ValidatePattern('\Anative-deps-[0-9]{1,6}\z')]
    [string]$DepsName,
    [switch]$Bundle
)
$ErrorActionPreference = 'Stop'
if ($PSVersionTable.PSVersion.Major -lt 7) { throw 'Use PowerShell 7.' }

# Dot-source the exact inventory and path checks used by staging. Never
# bundle the executable in src-tauri/target/release, which can be the old app.
$AuditArgs = @{ Name = $Name; AuditOnly = $true }
if ($DepsName) { $AuditArgs.DepsName = $DepsName }
. (Join-Path $PSScriptRoot 'build-windows-native-runtime.ps1') @AuditArgs
. (Join-Path $PSScriptRoot 'windows-native-bundle.ps1')

$Maps = foreach ($File in 'tauri.conf.json','tauri.windows.conf.json') {
    $Path = Join-Path $Root "src-tauri/$File"
    Assert-VayunPlainPath $Path
    $Config = [IO.File]::ReadAllText($Path) | ConvertFrom-Json -AsHashtable
    $Config.bundle.resources
}
$Hook = Join-Path $Root 'src-tauri/windows/native-clean-machine.nsh'
Assert-VayunPlainPath $Hook
$Patch = New-VayunNativeBundlePatch -Name $Name -Maps $Maps -Files @($Hashes.Keys)
$Base = Join-Path $Work 'installer-target'
if (!(Test-Path -LiteralPath $Base)) { New-Item -ItemType Directory -Path $Base | Out-Null }
Assert-VayunPlainPath $Base -Directory
$Folder = Join-Path $Base ([guid]::NewGuid().ToString('N'))
$Bin = Join-Path $Folder 'release'
$StagedDesktop = Join-Path $Bin 'vayun.exe'
$PatchPath = Join-Path $Folder 'tauri.clean-machine.conf.json'
New-Item -ItemType Directory -Path $Folder | Out-Null
Assert-VayunPlainPath $Folder -Directory
New-Item -ItemType Directory -Path $Bin | Out-Null
Assert-VayunPlainPath $Bin -Directory
[IO.File]::Copy((Join-Path $Output 'vayun.exe'), $StagedDesktop)
if ((Get-VayunDigest $StagedDesktop) -cne $Hashes['vayun.exe']) { throw 'Changed native executable.' }
$Bytes = [Text.UTF8Encoding]::new($false).GetBytes(($Patch | ConvertTo-Json -Depth 10))
$Writer = [IO.File]::Open($PatchPath, [IO.FileMode]::CreateNew, [IO.FileAccess]::Write)
try { $Writer.Write($Bytes, 0, $Bytes.Length) } finally { $Writer.Dispose() }
if (!$Bundle) {
    Write-Output "Prepared $PatchPath. No installer was built."
    return
}

# Use the checked-out CLI directly. Do not invoke the package manager or
# the compatibility build. Require cached installer tools before starting.
$Cli = Join-Path $Root 'node_modules/@tauri-apps/cli/tauri.js'
Assert-VayunPlainPath $Cli
foreach ($InputFile in 'NSIS-3.13/makensis.exe','NSIS-plugins/nsis_tauri_utils-0.6.1/Plugins/x86-unicode/nsis_tauri_utils.dll',
    'NSIS-plugins/nsis_tauri_utils-0.6.1/Plugins/amd64-unicode/nsis_tauri_utils.dll') {
    if (!(Test-Path -LiteralPath (Join-Path $env:LOCALAPPDATA "tauri/$InputFile") -PathType Leaf)) {
        throw 'The reviewed offline NSIS tools must already be available.'
    }
}
$PreviousTarget = $env:CARGO_TARGET_DIR
$PreviousOffline = $env:CARGO_NET_OFFLINE
$PreviousConfig = $env:TAURI_CONFIG
Push-Location -LiteralPath $Root
try {
    $env:CARGO_TARGET_DIR = $Folder
    $env:CARGO_NET_OFFLINE = 'true'
    $env:TAURI_CONFIG = $null
    node $Cli bundle --bundles nsis --config $PatchPath
    if ($LASTEXITCODE) { throw 'Native NSIS bundling failed.' }
} finally {
    $env:CARGO_TARGET_DIR = $PreviousTarget
    $env:CARGO_NET_OFFLINE = $PreviousOffline
    $env:TAURI_CONFIG = $PreviousConfig
    Pop-Location
}

Assert-VayunInventory $Output $Hashes
if ((Get-VayunDigest $StagedDesktop) -cne $Hashes['vayun.exe']) { throw 'Bundling changed the application.' }
$ManifestPath = Join-Path $Bin 'nsis/x64/installer.nsi'
Assert-VayunPlainPath $ManifestPath
Assert-VayunBundleManifest -Lines ([IO.File]::ReadAllLines($ManifestPath)) -Name $Name -DesktopPath $StagedDesktop `
    -HookPath $Hook -PackagePath $Output -Files @($Hashes.Keys) -Version $AppVersion
$Result = Join-Path $Bin 'bundle/nsis'
Assert-VayunPlainPath $Result -Directory
$Candidates = @(Get-ChildItem -LiteralPath $Result -Force -File -Filter '*-setup.exe')
if ($Candidates.Count -ne 1) { throw 'Expected one fresh NSIS installer.' }
$Installer = $Candidates[0].FullName
$Digest = Get-VayunDigest $Installer
$InstallerInfo = [Diagnostics.FileVersionInfo]::GetVersionInfo($Installer)
Assert-VayunNativeProductVersion $AppVersion $InstallerInfo.ProductVersion
Write-Output "Clean Windows VM candidate $Installer SHA256 $Digest. Installation has not been run."
