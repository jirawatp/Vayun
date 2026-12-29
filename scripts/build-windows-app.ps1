# Build the Windows executable with anonymous Rust source locations. The app
# runs its worker, voice and desktop driver itself. It ships no interpreter
# and no second desktop program. The portable Demo has a separate entry point.
# Usage: scripts\build-windows-app.ps1 [-Package]
#   -Package  also stages what build-exe.ps1 prepares: the notices, the MCP
#             launcher and the speech runtime libraries
# For a separate package in PowerShell 7, choose a fresh name and reviewed inputs.
# Not under the Windows guard, whose memory limit is too low for the compiler:
# -NativeRuntime -Name native-runtime-123 -DepsName native-deps-01 [-BuildInputs]
[CmdletBinding(DefaultParameterSetName = 'Standard', PositionalBinding = $false)]
param(
    [Parameter(ParameterSetName = 'Standard')][switch]$Package,
    [Parameter(ParameterSetName = 'Native')][switch]$NativeRuntime,
    [Parameter(ParameterSetName = 'Native')][string]$Name,
    [Parameter(ParameterSetName = 'Native')][string]$DepsName,
    [Parameter(ParameterSetName = 'Native')][switch]$BuildInputs
)
$ErrorActionPreference = "Stop"
if ($PSCmdlet.ParameterSetName -eq 'Native') {
    . "$PSScriptRoot\windows-native-entry.ps1"
    $StageArgs = Get-VayunNativeStageArgs -NativeRuntime:$NativeRuntime -Name $Name -DepsName $DepsName
    & "$PSScriptRoot\build-windows-native-runtime.ps1" @StageArgs -BuildInputs:$BuildInputs
    return
}

# Standard build.
$Root = Split-Path -Parent $PSScriptRoot
. "$PSScriptRoot\windows-rustflags.ps1"
. "$PSScriptRoot\windows-native-bundle.ps1"
$Cli = Join-Path $Root 'node_modules/@tauri-apps/cli/tauri.js'
if (!(Test-Path -LiteralPath $Cli -PathType Leaf)) { throw 'Run npm ci first.' }
$Release = [IO.Path]::GetFullPath((Join-Path $Root 'src-tauri/target/release'))
$Desktop = Join-Path $Release 'vayun.exe'
$Sources = Get-VayunWindowsSources $Root
$Staged = @('bridge/openskydive_bridge/providers.json')
# Plain Cargo builds and tests never merge these overlays. The arguments go to
# the CLI as they are, without the npm shim.
$Options = @()
if ($Package) {
    $Options += '--config', 'src-tauri/tauri.licenses.conf.json', '--config', 'src-tauri/tauri.mcp-win.conf.json'
    $Options += '--config', 'src-tauri/tauri.speech-libs-win.conf.json'
    $Staged = $VayunWindowsResources
}
Move-VayunRetiredResources $Root
$FlagsBefore = $env:CARGO_ENCODED_RUSTFLAGS
$EncodingBefore = Set-VayunOutputEncoding
Push-Location -LiteralPath $Root
try {
    $env:CARGO_ENCODED_RUSTFLAGS = Get-VayunWindowsRustFlags
    # Cargo reports what it built. The finished program is inspected below.
    $Built = 0
    $Embedded = $false
    $CargoOptions = @('--', '--config', (Join-Path $Root 'src-tauri/native-release.toml'), '--message-format=json-render-diagnostics')
    node $Cli build --no-bundle @Options @CargoOptions | ForEach-Object {
        if ($_ -notmatch '^\{"reason":"') { return $_ }
        if ($_ -notmatch '^\{"reason":"compiler-artifact"' -or $_ -notmatch '"name":"(vayun|tauri)"') { return }
        $Artifact = $_ | ConvertFrom-Json
        if ($Artifact.target.name -ceq 'tauri' -and 'custom-protocol' -cin $Artifact.features) { $Embedded = $true }
        if ($Artifact.target.name -ceq 'vayun' -and 'bin' -cin $Artifact.target.kind) {
            if (!(Test-VayunDesktopArtifact $Artifact $Desktop)) { throw 'Expected a release build of the app without Cargo features.' }
            $Built++
        }
    }
    if ($LASTEXITCODE) { throw "Windows release build failed." }
    if ($Built -ne 1 -or !$Embedded) { throw 'Cargo did not report a release build of the app with its pages.' }
    # Tauri copies incrementally, so check the copies beside the app too.
    foreach ($File in $Staged) {
        $Copy = Join-Path $Release $File
        if (!(Test-Path -LiteralPath $Copy -PathType Leaf) -or
            (Get-FileHash -LiteralPath $Copy -Algorithm SHA256).Hash -ne (Get-FileHash -LiteralPath $Sources[$File] -Algorithm SHA256).Hash) {
            throw "Missing or stale Windows resource: $File"
        }
        if ($File -match '\.(exe|dll)$') { Assert-VayunNativeImage ([IO.File]::ReadAllBytes($Copy)) }
    }
    Assert-VayunExecutable $Desktop -Desktop
} finally {
    [void](Set-VayunOutputEncoding $EncodingBefore)
    $env:CARGO_ENCODED_RUSTFLAGS = $FlagsBefore
    Pop-Location
}
