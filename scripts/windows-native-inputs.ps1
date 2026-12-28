# Optional first-party refresh for a new stage. Run serially under the same
# Windows job as the desktop build. Reuse the ordinary generated inputs
# checked by the independent package audit, never the shipping release target.
function Invoke-VayunNativeInputs {
    $Checker = Join-Path $Root 'node_modules/typescript/bin/tsc'
    $Bundler = Join-Path $Root 'node_modules/vite/bin/vite.js'
    Assert-VayunPlainPath $Checker
    Assert-VayunPlainPath $Bundler
    foreach ($Folder in 'dist', 'build/launcher', 'build/native', 'build/native/screen-stream-win',
            'build/vision', 'build/vision/release', 'build/speech', 'build/speech/release') {
        $Path = Join-Path $Root $Folder
        if (Test-Path -LiteralPath $Path) { Assert-VayunPlainPath $Path -Directory }
    }
    foreach ($InputPath in 'build/launcher/vayun-mcp.exe', 'build/native/screen-stream-win/vayun-screen-stream.exe',
            'build/vision/release/vayun_vision.dll', 'build/speech/release/vayun_speech.dll') {
        $Path = Join-Path $Root $InputPath
        if (Test-Path -LiteralPath $Path) { Assert-VayunPlainPath $Path -CargoFile:($Path.EndsWith('.dll')) }
    }
    . "$PSScriptRoot\windows-rustflags.ps1"
    $PreviousFlags = $env:CARGO_ENCODED_RUSTFLAGS
    Push-Location -LiteralPath $Root
    try {
        # Local tools only. Do not install packages or run lifecycle hooks.
        node $Checker --noEmit
        if ($LASTEXITCODE) { throw 'Windows frontend type check failed.' }
        node $Bundler build
        if ($LASTEXITCODE) { throw 'Windows frontend build failed.' }
        Assert-VayunPlainPath (Join-Path $Root 'dist/index.html')

        & "$PSScriptRoot\build-screen-stream-win.ps1"
        & "$PSScriptRoot\build-windows-mcp.ps1" -Stage -Isolated
        $env:CARGO_ENCODED_RUSTFLAGS = Get-VayunWindowsRustFlags
        foreach ($Library in 'vision', 'speech') {
            cargo build --offline --locked --release --jobs 1 --manifest-path "native/$Library/Cargo.toml" --target-dir "build/$Library"
            if ($LASTEXITCODE) { throw "Windows $Library library build failed." }
        }
    } finally {
        $env:CARGO_ENCODED_RUSTFLAGS = $PreviousFlags
        Pop-Location
    }
}
