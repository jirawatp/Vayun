# Build only the standalone stdio executable. Leave the desktop app and installer untouched.
param([switch]$Profiler, [switch]$Stage)
if ($Profiler -and $Stage) { throw "A profiling binary must never be packaged." }
$ErrorActionPreference = 'Stop'
$Feature = if ($Profiler) { 'mcp-profiler' } else { 'mcp-launcher' }
. "$PSScriptRoot\windows-rustflags.ps1"
$root = Split-Path -Parent $PSScriptRoot
$before = $env:CARGO_ENCODED_RUSTFLAGS
Push-Location $root
try {
    $env:CARGO_ENCODED_RUSTFLAGS = Get-VayunWindowsRustFlags
    # Optimize the standalone package together in fewer units. Do not change the desktop build.
    cargo build --locked --release --manifest-path src-tauri/Cargo.toml --features $Feature --bin vayun-mcp --config src-tauri/native-release.toml --config 'profile.release.package.vayun.opt-level="s"' --config 'profile.release.package.vayun.codegen-units=8'
    if ($LASTEXITCODE) { throw "Native MCP launcher build failed." }
    & bridge/.venv/Scripts/python.exe -I -B scripts/check_windows_paths.py src-tauri/target/release/vayun-mcp.exe
    if ($LASTEXITCODE) { throw "Native MCP launcher path check failed." }
    if ($Stage) {
        $dir = Join-Path $root 'build/launcher'
        New-Item -ItemType Directory -Path $dir -Force | Out-Null
        Copy-Item -LiteralPath 'src-tauri/target/release/vayun-mcp.exe' -Destination (Join-Path $dir 'vayun-mcp.exe')
    }
} finally {
    $env:CARGO_ENCODED_RUSTFLAGS = $before
    Pop-Location
}
