# Build the Windows executable with anonymous Rust source locations.
# The installer also stages its runtime. The portable Demo has a separate entry point.
# Under the Windows guard, choose a fresh native package and reviewed inputs:
# -NativeRuntime -Name native-runtime-123 -DepsName native-deps-01 [-BuildInputs]
[CmdletBinding(DefaultParameterSetName = 'Compatibility', PositionalBinding = $false)]
param(
    [Parameter(ParameterSetName = 'Compatibility')][switch]$WithRuntime,
    [Parameter(ParameterSetName = 'Compatibility')][switch]$NativeDrive,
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

# Compatibility build.
$Root = Split-Path -Parent $PSScriptRoot
. "$PSScriptRoot\windows-rustflags.ps1"
. "$PSScriptRoot\windows-artifact.ps1"
$FlagsBefore = $env:CARGO_ENCODED_RUSTFLAGS
# Stage the Rust pixel library in both release profiles. Plain Cargo builds
# and tests never merge this overlay or need the compiled library.
$Options = @('--config', 'src-tauri/tauri.vision-win.conf.json', '--config', 'src-tauri/tauri.speech-win.conf.json')
if ($WithRuntime) {
    $Options += '--config', 'src-tauri/tauri.runtime.conf.json', '--config', 'src-tauri/tauri.licenses.conf.json'
    $Options += '--config', 'src-tauri/tauri.screen-stream-win.conf.json', '--config', 'src-tauri/tauri.driver-win.conf.json'
    $Options += '--config', 'src-tauri/tauri.speech-libs-win.conf.json'
    $Python = Join-Path $Root 'build/runtime/python.exe'
    & $Python -I -B "$PSScriptRoot\prepare_windows_driver.py" prior-stage --speech
    if ($LASTEXITCODE) { throw "Windows driver or speech staging inputs are invalid." }
}
# Tauri copies current resources incrementally. Clear only retired generated
# files so an older target cannot put retired modules back into the app.
# Windows uses Rust for setup and doctor, retaining runtime_probe for import
# checks. Other platforms still use these entry points and their own backends.
$WindowsOmitted = @('running_apps','voice_models','x11','gui_actor_mlx','doctor','textedit_save','shell_ui','screen_text','appearance','color_block','region_guard','voice_overlap','voice_ledger')
$Staged = $Root
foreach ($Part in 'src-tauri', 'target', 'release', 'bridge', 'openskydive_bridge') {
    $Staged = Join-Path $Staged $Part
    if (!(Test-Path -LiteralPath $Staged)) { break }
    if ((Get-Item -LiteralPath $Staged -Force).Attributes -band [IO.FileAttributes]::ReparsePoint) {
        throw "Refusing to clean a redirected build resource directory: $Staged"
    }
}
if ((Split-Path -Leaf $Staged) -eq 'openskydive_bridge' -and (Test-Path -LiteralPath $Staged -PathType Container)) {
    foreach ($Module in 'app_link','remote_control','remote_state','mcp_forms','mcp_plan','mcp_server','decision_model') {
        $Source = Join-Path $Root "bridge/openskydive_bridge/$Module.py"
        $Copy = Join-Path $Staged "$Module.py"
        if (!(Test-Path -LiteralPath $Source) -and (Test-Path -LiteralPath $Copy -PathType Leaf)) {
            Remove-Item -LiteralPath $Copy
        }
    }
    foreach ($Module in $WindowsOmitted) {
        $Copy = Join-Path $Staged "$Module.py"
        if (Test-Path -LiteralPath $Copy -PathType Leaf) {
            Remove-Item -LiteralPath $Copy
        }
    }
}
Push-Location $Root
try {
    $env:CARGO_ENCODED_RUSTFLAGS = Get-VayunWindowsRustFlags
    cargo build --locked --release --manifest-path native/vision/Cargo.toml --target-dir build/vision
    if ($LASTEXITCODE) { throw "Windows vision library build failed." }
    cargo build --locked --release --manifest-path native/speech/Cargo.toml --target-dir build/speech
    if ($LASTEXITCODE) { throw "Windows speech library build failed." }
    if ($NativeDrive) {
        $profile = Join-Path $Root 'src-tauri/native-release.toml'
        npm run tauri -- build --no-bundle @Options --features native-drive -- --config $profile
    } else {
        npm run tauri -- build --no-bundle @Options
    }
    if ($LASTEXITCODE) { throw "Windows release build failed." }
    # Check the result of Tauri's platform merge, including incremental builds.
    $SourceDir = Join-Path $Root 'bridge/openskydive_bridge'
    $StageDir = Join-Path $Root 'src-tauri/target/release/bridge/openskydive_bridge'
    $Expected = @(Get-ChildItem -LiteralPath $SourceDir -File -Filter '*.py' |
        Where-Object { $_.BaseName -notin $WindowsOmitted } | Select-Object -ExpandProperty Name)
    $Actual = @(Get-ChildItem -LiteralPath $StageDir -File -Filter '*.py' | Select-Object -ExpandProperty Name)
    if (!$Expected.Count -or !$Actual.Count -or (Compare-Object -ReferenceObject $Expected -DifferenceObject $Actual -CaseSensitive)) {
        throw "Staged Python bridge files differ from the Windows release list. Check tauri.windows.conf.json and stale target files."
    }
    # File names alone cannot distinguish the Windows adapters from
    # their checkout implementations or spot an older copy of the DLL.
    $NativeResources = @{
        'speech_detect.py' = 'bridge/windows/speech_detect.py'
        'local_words.py' = 'bridge/windows/local_words.py'
        'voice_decide.py' = 'bridge/windows/voice_decide.py'
        'voice_numbers.py' = 'bridge/windows/voice_numbers.py'
        'vayun_speech.dll' = 'build/speech/release/vayun_speech.dll'
        'pixel_types.py' = 'bridge/openskydive_bridge/pixel_types.py'
        'pixels.py' = 'bridge/windows/pixels.py'
        'same_control.py' = 'bridge/windows/same_control.py'
        'vayun_vision.dll' = 'build/vision/release/vayun_vision.dll'
    }
    foreach ($Name in $NativeResources.Keys) {
        $InputFile = Join-Path $Root ($NativeResources[$Name])
        $StagedFile = Join-Path $StageDir $Name
        if (!(Test-Path -LiteralPath $InputFile -PathType Leaf) -or
            !(Test-Path -LiteralPath $StagedFile -PathType Leaf) -or
            (Get-FileHash -LiteralPath $InputFile -Algorithm SHA256).Hash -ne
            (Get-FileHash -LiteralPath $StagedFile -Algorithm SHA256).Hash) {
            throw "Missing or stale Windows native resource: $Name"
        }
    }
    if ($WithRuntime) {
        & $Python -I -B "$PSScriptRoot\prepare_windows_driver.py" check --speech
        if ($LASTEXITCODE) { throw "Staged Windows driver or speech library is missing or stale." }
    }
    Assert-VayunExecutable (Join-Path $Root 'src-tauri/target/release/vayun.exe')
} finally {
    $env:CARGO_ENCODED_RUSTFLAGS = $FlagsBefore
    Pop-Location
}
