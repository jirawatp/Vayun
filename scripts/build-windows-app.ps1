# Build the Windows executable with anonymous Rust source locations.
# The installer also stages its runtime. Demo provides its own standard-library runtime.
param([switch]$WithRuntime)
$ErrorActionPreference = "Stop"
$Root = Split-Path -Parent $PSScriptRoot
$FlagsBefore = $env:CARGO_ENCODED_RUSTFLAGS
$Flags = @()
if ($FlagsBefore) {
    $Flags += $FlagsBefore
} elseif ($env:RUSTFLAGS) {
    $Flags += $env:RUSTFLAGS.Trim() -split '\s+'
}
# An encoded separator preserves spaces in the user's home and checkout names.
$Flags += "--remap-path-prefix=$HOME=/build/home", "--remap-path-prefix=$Root=/build/vayun"
$Options = @()
if ($WithRuntime) {
    $Options += '--config', 'src-tauri/tauri.runtime.conf.json', '--config', 'src-tauri/tauri.licenses.conf.json'
    $Options += '--config', 'src-tauri/tauri.screen-stream-win.conf.json'
}
Push-Location $Root
try {
    $env:CARGO_ENCODED_RUSTFLAGS = $Flags -join [char]31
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
