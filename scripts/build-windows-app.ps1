# Build the Windows executable with anonymous Rust source locations.
# The installer also stages its runtime. Demo provides its own standard-library runtime.
param([switch]$WithRuntime, [switch]$NativeHandoff, [switch]$NativeDrive)
$ErrorActionPreference = "Stop"
$Root = Split-Path -Parent $PSScriptRoot
. "$PSScriptRoot\windows-rustflags.ps1"
$FlagsBefore = $env:CARGO_ENCODED_RUSTFLAGS
$Options = @()
if ($NativeDrive) {
    $Options += '--features', 'native-mcp-drive'
} elseif ($NativeHandoff) {
    $Options += '--features', 'native-mcp-handoff'
}
if ($WithRuntime) {
    $Options += '--config', 'src-tauri/tauri.runtime.conf.json', '--config', 'src-tauri/tauri.licenses.conf.json'
    $Options += '--config', 'src-tauri/tauri.screen-stream-win.conf.json'
}
if ($NativeHandoff -or $NativeDrive) {
    $Options += '--', '--config', (Join-Path $Root 'src-tauri/native-release.toml')
}
Push-Location $Root
try {
    $env:CARGO_ENCODED_RUSTFLAGS = Get-VayunWindowsRustFlags
    npm run tauri -- build --no-bundle @Options
    if ($LASTEXITCODE) { throw "Windows release build failed." }
    if ($WithRuntime) {
        $Python = Join-Path $Root 'build/runtime/python.exe'
    } else {
        $Python = uv python find --managed-python 3.12
        if ($LASTEXITCODE) { throw "Install a uv-managed Python 3.12 first." }
    }
    & $Python -I -B scripts/check_windows_paths.py src-tauri/target/release/vayun.exe
    if ($LASTEXITCODE) { throw "Windows release path check failed." }
} finally {
    $env:CARGO_ENCODED_RUSTFLAGS = $FlagsBefore
    Pop-Location
}
