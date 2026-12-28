# Build only the standalone stdio executable. Leave the desktop app and installer untouched.
param([switch]$Profiler, [switch]$Stage, [switch]$Isolated)
if ($Profiler -and $Stage) { throw "A profiling binary must never be packaged." }
if ($Isolated -and !$Stage) { throw 'The isolated target is reserved for the staged launcher.' }
$ErrorActionPreference = 'Stop'
$Feature = if ($Profiler) { 'mcp-profiler' } else { 'mcp-launcher' }
. "$PSScriptRoot\windows-rustflags.ps1"
. "$PSScriptRoot\windows-artifact.ps1"
$root = Split-Path -Parent $PSScriptRoot
$Target = Join-Path $root 'src-tauri/target'
$BuildOptions = @()
if ($Isolated) {
    $Target = Join-Path $root 'build/native-runtime-cargo'
    $BuildOptions = @('--offline', '--jobs', '1', '--target-dir', $Target)
}
$before = $env:CARGO_ENCODED_RUSTFLAGS
$ConfigBefore = $env:TAURI_CONFIG
Push-Location -LiteralPath $root
try {
    # The package build script also runs for --bin vayun-mcp. Keep the
    # automatic desktop resource maps out of this shared release target.
    $env:TAURI_CONFIG = Get-VayunIsolatedConfig (Join-Path $root 'src-tauri/tauri.native-runtime.conf.json')
    $env:CARGO_ENCODED_RUSTFLAGS = Get-VayunWindowsRustFlags
    # Optimize the standalone package together in fewer units. Do not change the desktop build.
    # Windows PowerShell 5.1 drops double quotes inside an argument, so TOML's single quotes hold the string.
    cargo build --locked --release --manifest-path src-tauri/Cargo.toml --features $Feature --bin vayun-mcp --config src-tauri/native-release.toml --config "profile.release.package.vayun.opt-level='s'" --config 'profile.release.package.vayun.codegen-units=8' @BuildOptions
    if ($LASTEXITCODE) { throw "Native MCP launcher build failed." }
    $Binary = Join-Path $Target 'release/vayun-mcp.exe'
    Assert-VayunExecutable $Binary -AllowProfiler:$Profiler
    if ($Stage) {
        $dir = Join-Path $root 'build/launcher'
        New-Item -ItemType Directory -Path $dir -Force | Out-Null
        Copy-Item -LiteralPath $Binary -Destination (Join-Path $dir 'vayun-mcp.exe')
    }
} finally {
    $env:TAURI_CONFIG = $ConfigBefore
    $env:CARGO_ENCODED_RUSTFLAGS = $before
    Pop-Location
}
