# Exercise argument binding and dispatch with inert child scripts. The fixture
# contains neither standard build code nor any compiler, CLI or installer.
$ErrorActionPreference = 'Stop'
$Scripts = Split-Path -Parent $PSScriptRoot
$Root = Split-Path -Parent $Scripts
. "$Scripts\windows-native-entry.ps1"

function Assert-VayunRejected([scriptblock]$Action) {
    try { $null = & $Action } catch { return }
    throw 'Unexpectedly accepted a disallowed native request.'
}
function Read-VayunBuildSource([string]$File) {
    $Path = Join-Path $Scripts $File
    $Issues = $null
    $null = [Management.Automation.Language.Parser]::ParseFile($Path, [ref]$null, [ref]$Issues)
    if ($Issues.Count) { throw $Issues[0] }
    return [IO.File]::ReadAllText($Path)
}
function Assert-VayunPlainPath([string]$Path) {
    if (!(Test-Path -LiteralPath $Path -PathType Leaf)) { throw 'Missing version fixture.' }
}
function Assert-VayunRoute([string]$Path, $Options, [string]$Expected) {
    $Actual = @(& $Path @Options) -join ','
    if ($Actual -cne $Expected) { throw "Unexpected build route: $Actual" }
}

$Temporary = [IO.Path]::GetFullPath([IO.Path]::GetTempPath())
$Leaf = 'vayun-entry-' + [guid]::NewGuid().ToString('N')
$Fixture = [IO.Path]::Combine($Temporary, $Leaf)
New-Item -ItemType Directory -Path $Fixture | Out-Null
try {
    foreach ($File in 'build-windows-app.ps1', 'build-exe.ps1') {
        $Source = Read-VayunBuildSource $File
        $End = $Source.IndexOf('# Standard build.', [StringComparison]::Ordinal)
        if ($End -lt 0) { throw 'Missing standard build boundary.' }
        $Route = $Source.Substring(0, $End)
        if ($Route -match '(?im)^\s*(Start-Process|Set-Location|Invoke-Expression|node|cargo|npm|npx|python|uv)\b|\.py\b') {
            throw 'A native route reached the standard build.'
        }
        [IO.File]::WriteAllText((Join-Path $Fixture $File), $Route + "Write-Output 'standard'")
    }
    [IO.File]::WriteAllText((Join-Path $Fixture 'windows-native-entry.ps1'), (Read-VayunBuildSource 'windows-native-entry.ps1'))
    [IO.File]::WriteAllText((Join-Path $Fixture 'build-windows-native-runtime.ps1'), @'
[CmdletBinding()]param([string]$Name, [string]$DepsName, [switch]$BuildInputs)
if ($Name -eq 'native-runtime-404') { throw 'Stage failed.' }
"app/$Name/$DepsName/$($BuildInputs.IsPresent)"
'@)
    [IO.File]::WriteAllText((Join-Path $Fixture 'build-windows-native-installer.ps1'), @'
[CmdletBinding()]param([string]$Name, [string]$DepsName, [switch]$Bundle)
$Calls.Installer++
"setup/$Name/$DepsName/$($Bundle.IsPresent)"
'@)
    $App = Join-Path $Fixture 'build-windows-app.ps1'
    $Setup = Join-Path $Fixture 'build-exe.ps1'
    $Calls = @{ Installer = 0 }
    $Request = @{ NativeRuntime = $true; Name = 'native-runtime-12'; DepsName = 'native-deps-01' }
    $Fresh = $Request + @{ BuildInputs = $true }
    $Reuse = $Request + @{ FromStage = $true }
    $Stage = 'app/native-runtime-12/native-deps-01'
    $Bundle = 'setup/native-runtime-12/native-deps-01/True'
    Assert-VayunRoute $App @{} 'standard'
    Assert-VayunRoute $App @{ Package = $true } 'standard'
    Assert-VayunRoute $Setup @{} 'standard'
    Assert-VayunRoute $Setup @{ Install = $true } 'standard'
    Assert-VayunRoute $App $Request "$Stage/False"
    Assert-VayunRoute $App $Fresh "$Stage/True"
    Assert-VayunRoute $Setup $Request "$Stage/False,$Bundle"
    Assert-VayunRoute $Setup $Fresh "$Stage/True,$Bundle"
    Assert-VayunRoute $Setup $Reuse $Bundle

    foreach ($File in $App, $Setup) {
        Assert-VayunRejected { & $File -NativeRuntime }
        Assert-VayunRejected { & $File -NativeRuntime:$false }
        Assert-VayunRejected { & $File -Name native-runtime-01 -DepsName native-deps-01 }
        Assert-VayunRejected { & $File -NativeRuntime -Name native-runtime-01 }
        Assert-VayunRejected { & $File -NativeRuntime -Name ../other -DepsName native-deps-01 }
        Assert-VayunRejected { & $File -NativeRuntime -Name native-runtime-01 -DepsName ../other }
        Assert-VayunRejected { & $File @Request -UseReleaseCache }
    }
    Assert-VayunRejected { & $App @Request -Package }
    # The switches of the build that carried an interpreter are gone.
    Assert-VayunRejected { & $App -WithRuntime }
    Assert-VayunRejected { & $App -NativeDrive }
    Assert-VayunRejected { & $Setup @Request -Install }
    Assert-VayunRejected { & $Setup @Reuse -Install }
    Assert-VayunRejected { & $Setup @Reuse -BuildInputs }
    Assert-VayunRejected { & $Setup -NativeRuntime -Name native-runtime-404 -DepsName native-deps-01 }
    if ($Calls.Installer -ne 3) { throw 'Bundled after a refusal or failed stage.' }

    $Version = Get-VayunNativeVersion $Root
    Assert-VayunNativeProductVersion $Version $Version
    Assert-VayunRejected { Assert-VayunNativeProductVersion $Version '' }
    Assert-VayunRejected { Assert-VayunNativeProductVersion $Version "$Version-stale" }
    New-Item -ItemType Directory -Path (Join-Path $Fixture 'src-tauri') | Out-Null
    foreach ($File in 'package.json', 'src-tauri/tauri.conf.json', 'src-tauri/Cargo.toml',
            'src-tauri/tauri.windows.conf.json', 'src-tauri/tauri.native-runtime.conf.json') {
        [IO.File]::Copy((Join-Path $Root $File), (Join-Path $Fixture $File))
    }
    if ((Get-VayunNativeVersion $Fixture) -cne $Version) { throw 'Wrong fixture version.' }
    $Overlay = Join-Path $Fixture 'src-tauri/tauri.native-runtime.conf.json'
    [IO.File]::WriteAllText($Overlay, '{"version":"1.2.3"}')
    Assert-VayunRejected { Get-VayunNativeVersion $Fixture }
    [IO.File]::WriteAllText($Overlay, '{}')
    [IO.File]::WriteAllText((Join-Path $Fixture 'package.json'), '{"version":"stale"}')
    Assert-VayunRejected { Get-VayunNativeVersion $Fixture }
} finally {
    $Item = Get-Item -LiteralPath $Fixture -Force
    if ($Item.FullName -cne [IO.Path]::Combine($Temporary, $Leaf) -or
        $Item.Attributes -band [IO.FileAttributes]::ReparsePoint) { throw 'Unexpected entry fixture path.' }
    Remove-Item -LiteralPath $Item.FullName -Recurse -Force
}

$Runtime = Read-VayunBuildSource 'build-windows-native-runtime.ps1'
$Inputs = Read-VayunBuildSource 'windows-native-inputs.ps1'
$Launcher = Read-VayunBuildSource 'build-windows-mcp.ps1'
if ($Runtime.IndexOf('stage-windows-native-deps.ps1') -lt 0 -or
    $Runtime.IndexOf('stage-windows-native-deps.ps1') -ge $Runtime.IndexOf('Invoke-VayunNativeInputs') -or
    !$Runtime.Contains('Assert-VayunNativeProductVersion $AppVersion $Info.ProductVersion') -or
    !$Runtime.Contains('cargo build --offline --locked --release --jobs 1') -or $Inputs -match '\bcargo\b' -or
    !$Inputs.Contains('build-windows-mcp.ps1" -Stage -Isolated') -or
    !$Launcher.Contains("'build/native-runtime-cargo'") -or
    !$Launcher.Contains("'--offline', '--jobs', '1', '--target-dir', " + '$Target')) {
    throw 'Missing isolated build, dependency or version check.'
}
foreach ($File in 'build-windows-native-runtime.ps1', 'build-windows-native-installer.ps1', 'build-windows-mcp.ps1',
        'build-windows-app.ps1', 'windows-native-inputs.ps1', 'windows-native-entry.ps1', 'windows-rustflags.ps1',
        'windows-artifact.ps1', 'stage-windows-native-deps.ps1', 'windows-native-bundle.ps1', 'windows-native-notices.ps1',
        'windows-native-library-notices.ps1', 'provision-windows-native-deps.ps1', 'windows-speech-wheel.ps1') {
    $Source = Read-VayunBuildSource $File
    if ($Source -match '(?im)^\s*(?:&\s*)?(?:Start-Process|Invoke-Expression|npm|npx|uv|python|py|\$Python)\b') {
        throw "Unexpected process in $File."
    }
}
Write-Output 'Native entrypoint dispatch, version checks and offline routing passed.'
