# Build the Windows executable with anonymous Rust source locations. The app
# runs its worker, voice and desktop driver itself. It ships no interpreter
# and no second desktop program. The portable Demo has a separate entry point.
# Usage: scripts\build-windows-app.ps1 [-Package]
#   -Package  also stages what build-exe.ps1 prepares: the notices, the MCP
#             launcher and the speech runtime libraries
# Under the Windows guard, choose a fresh native package and reviewed inputs:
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
$Staged = @('bridge/openskydive_bridge/providers.json', 'bridge/openskydive_bridge/vayun_speech.dll', 'bridge/openskydive_bridge/vayun_vision.dll')
# Plain Cargo builds and tests never merge these overlays or need the compiled
# libraries. The arguments go to the CLI as they are, without the npm shim.
$Options = @('--config', 'src-tauri/tauri.vision-win.conf.json', '--config', 'src-tauri/tauri.speech-win.conf.json')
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
    cargo build --locked --release --manifest-path native/vision/Cargo.toml --target-dir build/vision
    if ($LASTEXITCODE) { throw "Windows vision library build failed." }
    cargo build --locked --release --manifest-path native/speech/Cargo.toml --target-dir build/speech
    if ($LASTEXITCODE) { throw "Windows speech library build failed." }
    # Cargo reports the features of what it built. Without native-runtime the
    # app would look for an interpreter that no Windows package contains.
    $Built = 0
    $Embedded = $false
    $CargoOptions = @('--', '--config', (Join-Path $Root 'src-tauri/native-release.toml'), '--message-format=json-render-diagnostics')
    node $Cli build --no-bundle @Options --features native-runtime @CargoOptions | ForEach-Object {
        if ($_ -notmatch '^\{"reason":"') { return $_ }
        if ($_ -notmatch '^\{"reason":"compiler-artifact"' -or $_ -notmatch '"name":"(vayun|tauri)"') { return }
        $Artifact = $_ | ConvertFrom-Json
        if ($Artifact.target.name -ceq 'tauri' -and 'custom-protocol' -cin $Artifact.features) { $Embedded = $true }
        if ($Artifact.target.name -ceq 'vayun' -and 'bin' -cin $Artifact.target.kind) {
            if ($Artifact.executable -ne $Desktop -or $Artifact.profile.test -ne $false -or
                'native-runtime' -cnotin $Artifact.features -or 'mcp-profiler' -cin $Artifact.features -or
                'portable-demo' -cin $Artifact.features) { throw 'Expected a release build with the native-runtime feature.' }
            $Built++
        }
    }
    if ($LASTEXITCODE) { throw "Windows release build failed." }
    if ($Built -ne 1 -or !$Embedded) { throw 'Cargo did not report a native-runtime build of the app.' }
    # Tauri copies incrementally, so check the copies beside the app too.
    foreach ($File in $Staged) {
        $Copy = Join-Path $Release $File
        if (!(Test-Path -LiteralPath $Copy -PathType Leaf) -or
            (Get-FileHash -LiteralPath $Copy -Algorithm SHA256).Hash -ne (Get-FileHash -LiteralPath $Sources[$File] -Algorithm SHA256).Hash) {
            throw "Missing or stale Windows resource: $File"
        }
        if ($File -match '\.(exe|dll)$') { Assert-VayunNativeImage ([IO.File]::ReadAllBytes($Copy)) }
    }
    Assert-VayunExecutable $Desktop
} finally {
    [void](Set-VayunOutputEncoding $EncodingBefore)
    $env:CARGO_ENCODED_RUSTFLAGS = $FlagsBefore
    Pop-Location
}
