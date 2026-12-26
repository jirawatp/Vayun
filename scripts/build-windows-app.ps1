# Build the Windows executable with anonymous Rust source locations.
# The installer also stages its runtime. Demo provides its own standard-library runtime.
param([switch]$WithRuntime, [switch]$NativeDrive)
$ErrorActionPreference = "Stop"
$Root = Split-Path -Parent $PSScriptRoot
. "$PSScriptRoot\windows-rustflags.ps1"
$FlagsBefore = $env:CARGO_ENCODED_RUSTFLAGS
$Options = @()
if ($WithRuntime) {
    $Options += '--config', 'src-tauri/tauri.runtime.conf.json', '--config', 'src-tauri/tauri.licenses.conf.json'
    $Options += '--config', 'src-tauri/tauri.screen-stream-win.conf.json'
}
# Tauri copies current resources incrementally. Clear only retired generated
# files so an older target cannot put retired MCP code back into the app.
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
}
Push-Location $Root
try {
    $env:CARGO_ENCODED_RUSTFLAGS = Get-VayunWindowsRustFlags
    if ($NativeDrive) {
        $profile = Join-Path $Root 'src-tauri/native-release.toml'
        npm run tauri -- build --no-bundle @Options --features native-drive -- --config $profile
    } else {
        npm run tauri -- build --no-bundle @Options
    }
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
