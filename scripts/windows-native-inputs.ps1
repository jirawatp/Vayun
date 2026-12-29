# Optional first-party refresh for a new stage. Run serially under the same
# Windows job as the desktop build. Reuse the ordinary generated inputs
# checked by the independent package audit, never the shipping release target.
function Invoke-VayunNativeInputs {
    $Checker = Join-Path $Root 'node_modules/typescript/bin/tsc'
    $Bundler = Join-Path $Root 'node_modules/vite/bin/vite.js'
    Assert-VayunPlainPath $Checker
    Assert-VayunPlainPath $Bundler
    foreach ($Folder in 'dist', 'build/launcher') {
        $Path = Join-Path $Root $Folder
        if (Test-Path -LiteralPath $Path) { Assert-VayunPlainPath $Path -Directory }
    }
    $Launcher = Join-Path $Root 'build/launcher/vayun-mcp.exe'
    if (Test-Path -LiteralPath $Launcher) { Assert-VayunPlainPath $Launcher }
    Push-Location -LiteralPath $Root
    try {
        # Local tools only. Do not install packages or run lifecycle hooks.
        node $Checker --noEmit
        if ($LASTEXITCODE) { throw 'Windows frontend type check failed.' }
        node $Bundler build
        if ($LASTEXITCODE) { throw 'Windows frontend build failed.' }
        Assert-VayunPlainPath (Join-Path $Root 'dist/index.html')

        & "$PSScriptRoot\build-windows-mcp.ps1" -Stage -Isolated
    } finally {
        Pop-Location
    }
}
