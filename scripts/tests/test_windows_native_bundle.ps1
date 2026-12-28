# Exercise only the merger and its inputs. No Cargo, CLI, NSIS, app or desktop.
$ErrorActionPreference = 'Stop'
$Scripts = Split-Path -Parent $PSScriptRoot
$Root = Split-Path -Parent $Scripts
. (Join-Path $Scripts 'windows-native-bundle.ps1')
function Read-VayunBundleResources([string]$Suffix) {
    $File = Join-Path $Root "src-tauri/tauri$Suffix.conf.json"
    return ([IO.File]::ReadAllText($File) | ConvertFrom-Json -AsHashtable).bundle.resources
}

$Maps = @((Read-VayunBundleResources ''), (Read-VayunBundleResources '.windows'))
$Files = @('vayun.exe', 'bridge/openskydive_bridge/providers.json')
foreach ($Group in 'licenses','mcp-win','screen-stream-win','driver-win','speech-libs-win','speech-win','vision-win') {
    $Files += @( (Read-VayunBundleResources ".$Group").Values )
}
$Name = 'native-runtime-123'
$Patch = New-VayunNativeBundlePatch $Name $Maps $Files
$Decoded = ($Patch | ConvertTo-Json -Depth 10) | ConvertFrom-Json -AsHashtable
$Final = @{}
foreach ($Map in ($Maps + @($Decoded.bundle.resources))) {
    foreach ($Key in $Map.Keys) {
        if ($null -eq $Map[$Key]) { $Final.Remove($Key) } else { $Final[$Key] = $Map[$Key] }
    }
}
if ($Decoded.productName -cne "Vayun Native QA $Name" -or
    $Decoded.identifier -cne "com.jirawatp.vayun.qa.$Name" -or $Decoded.mainBinaryName -cne 'vayun' -or
    $Final.Count -ne 16 -or $Decoded.bundle.targets.Count -ne 1 -or $Decoded.bundle.targets[0] -cne 'nsis' -or
    $Decoded.bundle.externalBin.Count -or $Decoded.bundle.createUpdaterArtifacts -or
    $Decoded.bundle.windows.webviewInstallMode.type -cne 'skip' -or
    $Decoded.bundle.windows.nsis.installMode -cne 'currentUser' -or
    $Decoded.bundle.windows.nsis.installerHooks -cne 'windows/native-clean-machine.nsh') {
    throw 'Unexpected native installer settings.'
}
foreach ($File in $Files) {
    if ($File -ceq 'vayun.exe') { continue }
    if ($Final["../build/$Name/$File"] -cne $File) { throw 'Unexpected resource destination.' }
}
$HookText = [IO.File]::ReadAllText((Join-Path $Root 'src-tauri/windows/native-clean-machine.nsh'))
if (!$HookText.Contains('!macro NSIS_HOOK_PREINSTALL') -or !$HookText.Contains('FindFirst $0 $1 "$INSTDIR\*"') -or
    !$HookText.Contains('FindNext $0 $1') -or
    !$HookText.Contains('Abort "') -or $HookText -match '(?im)^\s*(RMDir|Delete|Exec|ExecWait)\b') {
    throw 'Missing clean-machine restriction.'
}
function Assert-VayunBundleRejected([string]$Stage, [string[]]$Resources) {
    try { $null = New-VayunNativeBundlePatch $Stage $Maps $Resources }
    catch { return }
    throw 'Accepted an invalid stage or unexpected resource.'
}
Assert-VayunBundleRejected '../release' $Files
Assert-VayunBundleRejected $Name $Files[1..16]
foreach ($Bad in 'bridge/runtime/x.exe','bridge/worker.PY','pyThon312.dll','a/../b','a//b','x.zip',
    'x/.venv/env','C:/outside', 'a\file', '/outside', 'VAYUN.EXE') {
    $BadList = $Files.Clone()
    $BadList[1] = $Bad
    Assert-VayunBundleRejected $Name $BadList
}
# No setup executable is created. Use the same directive shapes as the
# local Tauri bundler, including paths relative to the real src-tauri tree.
$Desktop = Join-Path $Root 'build/fixture/release/vayun.exe'
$Hook = Join-Path $Root 'src-tauri/windows/native-clean-machine.nsh'
$Package = Join-Path $Root "build/$Name"
$Lines = @(
    ('!define PRODUCTNAME "Vayun Native QA ' + $Name + '"')
    ('!define BUNDLEID "com.jirawatp.vayun.qa.' + $Name + '"')
    '!define VERSION "1.2.3"'
    '!define MAINBINARYNAME "vayun"'
    ('!define MAINBINARYSRCPATH "' + $Desktop + '"')
    ('!include "' + $Hook + '"')
    'File "${MAINBINARYSRCPATH}"'
)
foreach ($File in $Files) {
    if ($File -ceq 'vayun.exe') { continue }
    $Relative = $File.Replace('/','\')
    $Lines += 'File /a "/oname=' + $Relative + '" "' + $Root + '\src-tauri\..\build\' + $Name + '\' + $Relative + '"'
}
Assert-VayunBundleManifest $Lines $Name $Desktop $Hook $Package $Files '1.2.3'
function Assert-VayunManifestRejected([string[]]$Invalid) {
    try { Assert-VayunBundleManifest $Invalid $Name $Desktop $Hook $Package $Files '1.2.3' }
    catch { return }
    throw 'Invalid generated installer manifest was accepted.'
}
Assert-VayunManifestRejected ($Lines + @('File "other.exe"'))
Assert-VayunManifestRejected ($Lines + @('File /a "/oname=runtime\script.py" "C:\old\script.py"'))
Assert-VayunManifestRejected ($Lines + @($Lines[-1]))
Assert-VayunManifestRejected ($Lines[0..($Lines.Count - 2)])
Assert-VayunManifestRejected ($Lines -replace 'Vayun Native QA native-runtime-123', 'Vayun')
Assert-VayunManifestRejected ($Lines -replace '!define VERSION .*', '!define VERSION "1.2.4"')
Assert-VayunManifestRejected ($Lines -notmatch '^!define VERSION ')
Assert-VayunManifestRejected ($Lines + @('!define VERSION "1.2.3"'))
Assert-VayunManifestRejected ($Lines -replace 'native-clean-machine.nsh', 'installer-hooks.nsh')
Assert-VayunManifestRejected ($Lines -replace 'fixture\\release', 'legacy\\release')
Assert-VayunManifestRejected ($Lines -replace 'build\\native-runtime-123', 'build\legacy')
$Main = Join-Path $Scripts 'build-windows-native-installer.ps1'
$ParseIssues = $null
$null = [Management.Automation.Language.Parser]::ParseFile($Main, [ref]$null, [ref]$ParseIssues)
if ($ParseIssues.Count) { throw $ParseIssues[0] }
$Source = [IO.File]::ReadAllText($Main)
foreach ($Marker in 'AuditOnly = $true', 'build-windows-native-runtime.ps1', 'if (!$Bundle)', 'node $Cli bundle --bundles nsis',
    '$env:CARGO_TARGET_DIR = $Folder', '$env:CARGO_TARGET_DIR = $PreviousTarget', 'Assert-VayunInventory $Output $Hashes',
    '-Version $AppVersion', 'Assert-VayunNativeProductVersion $AppVersion $InstallerInfo.ProductVersion') {
    if (!$Source.Contains($Marker)) { throw "Missing qualification check $Marker" }
}
if ($Source -match '(?im)^\s*(Start-Process|Invoke-Expression|npm|npx|cargo|python|Remove-Item)\b') {
    throw 'Unexpected process or change to an existing install.'
}
Write-Output 'Clean-machine native bundle controls passed. Exactly 16 mapped resources.'
