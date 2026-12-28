# Builds the Vayun installer for Windows (an NSIS setup .exe). The default
# installer includes the compatibility runtime, so it runs without a checkout.
# Usage: scripts\build-exe.ps1 [-Install]
#   -Install  also runs the installer silently for the current user
# Needs Rust (https://rustup.rs), Node.js and the Visual Studio C++ Build Tools. The installer is
# unsigned, so SmartScreen warns on first run: More info > Run anyway.
# Isolated clean-VM installer only. Run under the Windows guard with PowerShell 7.
# -NativeRuntime -Name native-runtime-123 -DepsName native-deps-01 [-BuildInputs | -FromStage]
# The default native route builds a fresh stage. -FromStage re-audits an existing one.
[CmdletBinding(DefaultParameterSetName = 'Compatibility', PositionalBinding = $false)]
param(
    [Parameter(ParameterSetName = 'Compatibility')][switch]$Install,
    [Parameter(ParameterSetName = 'Native')][switch]$NativeRuntime,
    [Parameter(ParameterSetName = 'Native')][string]$Name,
    [Parameter(ParameterSetName = 'Native')][string]$DepsName,
    [Parameter(ParameterSetName = 'Native')][switch]$BuildInputs,
    [Parameter(ParameterSetName = 'Native')][switch]$FromStage
)
$ErrorActionPreference = "Stop"
if ($PSCmdlet.ParameterSetName -eq 'Native') {
    . "$PSScriptRoot\windows-native-entry.ps1"
    $StageArgs = Get-VayunNativeStageArgs -NativeRuntime:$NativeRuntime -Name $Name -DepsName $DepsName -BuildInputs:$BuildInputs -FromStage:$FromStage
    if (!$FromStage) {
        & "$PSScriptRoot\build-windows-app.ps1" -NativeRuntime @StageArgs -BuildInputs:$BuildInputs
    }
    & "$PSScriptRoot\build-windows-native-installer.ps1" @StageArgs -Bundle
    return
}

# Compatibility build.
$Root = Split-Path -Parent $PSScriptRoot
Set-Location $Root

function Need($what, $how) { throw "Building Vayun needs $what. $how" }
if (-not (Get-Command cargo -ErrorAction SilentlyContinue)) { Need "Rust" "Install it from https://rustup.rs" }
if (-not (Get-Command npm -ErrorAction SilentlyContinue)) { Need "Node.js" "Install it from https://nodejs.org" }

if (-not (Test-Path node_modules)) { npm ci; if ($LASTEXITCODE) { exit $LASTEXITCODE } }
& "$Root\scripts\bundle-runtime.ps1"
$target = (rustc -vV | Select-String '^host: (.+)').Matches[0].Groups[1].Value
& "$Root\build\runtime\python.exe" -B -I "$Root\scripts\third_party_licenses.py" --out "$Root\build\THIRD_PARTY_LICENSES.txt" `
  --standard-texts "$Root\scripts\license-texts" --overrides "$Root\scripts\license-overrides.json" `
  --adapted "$Root\scripts\adapted-code.json" `
  --cargo-manifest "$Root\src-tauri\Cargo.toml" --node-root $Root `
  --rust-target $target --python-site "$Root\build\runtime\Lib\site-packages" --python-site-label bridge/runtime/Lib/site-packages
if ($LASTEXITCODE) { exit $LASTEXITCODE }
# The screen stream helper (watch_and_click's fast area mode). The installer puts it beside the bridge, where the
# bridge looks for it (screen_stream.windows_app_helper).
& "$Root\scripts\build-screen-stream-win.ps1"
if ($LASTEXITCODE) { exit $LASTEXITCODE }
& "$Root\scripts\build-windows-mcp.ps1" -Stage
if ($LASTEXITCODE) { exit $LASTEXITCODE }
& "$Root\scripts\build-windows-app.ps1" -WithRuntime -NativeDrive
npx tauri bundle --bundles nsis --config src-tauri\tauri.runtime.conf.json --config src-tauri\tauri.licenses.conf.json `
  --config src-tauri\tauri.screen-stream-win.conf.json --config src-tauri\tauri.vision-win.conf.json `
  --config src-tauri\tauri.speech-win.conf.json --config src-tauri\tauri.speech-libs-win.conf.json `
  --config src-tauri\tauri.driver-win.conf.json --config src-tauri\tauri.mcp-win.conf.json
if ($LASTEXITCODE) { exit $LASTEXITCODE }
$userPath = $env:PYTHONPATH
$env:PYTHONPATH = "$Root\src-tauri\target\release\bridge"
$env:VAYUN_CHECK_SCREEN_STREAM = "1"
try { & "src-tauri\target\release\bridge\runtime\python.exe" -B -s "$Root\scripts\check_runtime.py"; $failed = $LASTEXITCODE }
finally { $env:PYTHONPATH = $userPath; Remove-Item Env:VAYUN_CHECK_SCREEN_STREAM }
if ($failed) { throw "The installer's copy of the agent runtime is incomplete." }

$exe = Get-ChildItem "src-tauri\target\release\bundle\nsis\*-setup.exe" | Sort-Object LastWriteTime -Descending | Select-Object -First 1
Write-Host ""
Write-Host "Installer: $($exe.FullName)"

if ($Install) {
  Start-Process -FilePath $exe.FullName -ArgumentList "/S" -Wait
  Write-Host "Installed for the current user."
}
