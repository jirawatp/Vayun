# Builds the Vayun installer for Windows (an NSIS setup .exe). It holds ten
# files and no interpreter, script or managed program.
# Usage: scripts\build-exe.ps1 [-Install]
#   -Install  also runs the installer silently for the current user
# For Windows PowerShell 5.1 and PowerShell 7. Needs Rust (https://rustup.rs), Node.js and the Visual Studio
# C++ Build Tools. The installer is unsigned, so SmartScreen warns on first run: More info > Run anyway.
# Isolated clean-VM installer only. Run under the Windows guard with PowerShell 7.
# -NativeRuntime -Name native-runtime-123 -DepsName native-deps-01 [-BuildInputs | -FromStage]
# The default native route builds a fresh stage. -FromStage re-audits an existing one.
[CmdletBinding(DefaultParameterSetName = 'Standard', PositionalBinding = $false)]
param(
    [Parameter(ParameterSetName = 'Standard')][switch]$Install,
    [Parameter(ParameterSetName = 'Native')][switch]$NativeRuntime,
    [Parameter(ParameterSetName = 'Native')][string]$Name,
    [Parameter(ParameterSetName = 'Native')][string]$DepsName,
    [Parameter(ParameterSetName = 'Native')][switch]$BuildInputs,
    [Parameter(ParameterSetName = 'Native')][switch]$FromStage
)
$ErrorActionPreference = "Stop"
if ($PSCmdlet.ParameterSetName -eq 'Native') {
    . "$PSScriptRoot\windows-native-entry.ps1"
    $StageArgs = Get-VayunNativeStageArgs -NativeRuntime:$NativeRuntime -Name $Name -DepsName $DepsName -BuildInputs:$BuildInputs -FromStage:$FromStage
    if (!$FromStage) {
        & "$PSScriptRoot\build-windows-app.ps1" -NativeRuntime @StageArgs -BuildInputs:$BuildInputs
    }
    & "$PSScriptRoot\build-windows-native-installer.ps1" @StageArgs -Bundle
    return
}

# Standard build.
$Root = Split-Path -Parent $PSScriptRoot
Set-Location -LiteralPath $Root

function Need($what, $how) { throw "Building Vayun needs $what. $how" }
if (-not (Get-Command cargo -ErrorAction SilentlyContinue)) { Need "Rust" "Install it from https://rustup.rs" }
if (-not (Get-Command npm -ErrorAction SilentlyContinue)) { Need "Node.js" "Install it from https://nodejs.org" }
if (-not (Test-Path node_modules)) { npm ci; if ($LASTEXITCODE) { exit $LASTEXITCODE } }

. "$PSScriptRoot\windows-native-notices.ps1"
. "$PSScriptRoot\windows-native-entry.ps1"
. "$PSScriptRoot\windows-native-bundle.ps1"
$Sources = Get-VayunWindowsSources $Root
$Started = [DateTime]::UtcNow
& "$PSScriptRoot\provision-windows-native-deps.ps1"

# The notice writer reads Cargo's graph offline. Let Cargo fetch exactly that
# graph first, so a clean machine works too.
cargo metadata --format-version 1 --locked --filter-platform x86_64-pc-windows-msvc --manifest-path src-tauri/Cargo.toml --features 'native-runtime,tauri/custom-protocol,mcp-launcher' | Out-Null
if ($LASTEXITCODE) { throw 'Fetching the Rust crates failed.' }
$Assets = @{}
foreach ($File in 'bridge/windows-speech/lib/onnxruntime.dll', 'bridge/windows-speech/lib/sherpa-onnx-c-api.dll') {
    $Assets[$File] = (Get-FileHash -LiteralPath $Sources[$File] -Algorithm SHA256).Hash
}
$Fresh = Join-Path $Root "build/notices-$([guid]::NewGuid().ToString('N'))/THIRD_PARTY_LICENSES.txt"
Write-VayunNativeNotices -Root $Root -OutFile $Fresh -RuntimeAssets $Assets
[IO.File]::Delete($Sources['THIRD_PARTY_LICENSES.txt'])
[IO.File]::Move($Fresh, $Sources['THIRD_PARTY_LICENSES.txt'])
[IO.Directory]::Delete([IO.Path]::GetDirectoryName($Fresh), $false)

& "$PSScriptRoot\build-windows-mcp.ps1" -Stage
& "$PSScriptRoot\build-windows-app.ps1" -Package
node node_modules/@tauri-apps/cli/tauri.js bundle --bundles nsis --config src-tauri/tauri.licenses.conf.json `
  --config src-tauri/tauri.mcp-win.conf.json --config src-tauri/tauri.speech-win.conf.json `
  --config src-tauri/tauri.speech-libs-win.conf.json --config src-tauri/tauri.vision-win.conf.json
if ($LASTEXITCODE) { throw 'Building the installer failed.' }

# Check what Tauri packed: the script it gave to NSIS and every source in it.
$Version = ([IO.File]::ReadAllText((Join-Path $Root 'src-tauri/tauri.conf.json')) | ConvertFrom-Json).version
$Desktop = [IO.Path]::GetFullPath((Join-Path $Root 'src-tauri/target/release/vayun.exe'))
$Hook = [IO.Path]::GetFullPath((Join-Path $Root 'src-tauri/windows/installer-hooks.nsh'))
Assert-VayunStandardManifest -Lines ([IO.File]::ReadAllLines((Join-Path $Root 'src-tauri/target/release/nsis/x64/installer.nsi'))) `
  -DesktopPath $Desktop -HookPath $Hook -Sources $Sources -Version $Version
foreach ($File in $Sources.Keys) {
    if ($File -match '\.(exe|dll)$') { Assert-VayunNativeImage ([IO.File]::ReadAllBytes($Sources[$File])) }
}
Assert-VayunExecutable $Desktop
Assert-VayunExecutable $Sources['vayun-mcp.exe']
Assert-VayunNativeProductVersion $Version ([Diagnostics.FileVersionInfo]::GetVersionInfo($Desktop).ProductVersion)

$Exe = Get-ChildItem -LiteralPath (Join-Path $Root 'src-tauri/target/release/bundle/nsis') -Filter '*-setup.exe' -File | Sort-Object LastWriteTimeUtc -Descending | Select-Object -First 1
if (!$Exe -or $Exe.LastWriteTimeUtc -lt $Started) { throw 'Tauri reported success without a new installer.' }
Write-Host ""
Write-Host "Installer: $($Exe.FullName)"

if ($Install) {
  Start-Process -FilePath $Exe.FullName -ArgumentList "/S" -Wait
  Write-Host "Installed for the current user."
}
