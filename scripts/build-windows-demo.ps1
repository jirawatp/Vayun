# Build only the dedicated UI and executable. The package tool collects the notices separately.
$ErrorActionPreference = 'Stop'
$Root = Split-Path -Parent $PSScriptRoot
. "$PSScriptRoot\windows-rustflags.ps1"
$FlagsBefore = $env:CARGO_ENCODED_RUSTFLAGS
Push-Location $Root
try {
    $env:CARGO_ENCODED_RUSTFLAGS = Get-VayunWindowsRustFlags
    npm.cmd run build
    if ($LASTEXITCODE) { throw "Windows Demo frontend build failed." }
    cargo build --locked --release --manifest-path src-tauri/Cargo.toml --config src-tauri/native-release.toml `
        --bin vayun-demo --features portable-demo,tauri/custom-protocol
    if ($LASTEXITCODE) { throw "Windows Demo build failed." }
} finally {
    $env:CARGO_ENCODED_RUSTFLAGS = $FlagsBefore
    Pop-Location
}
