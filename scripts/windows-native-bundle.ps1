. (Join-Path $PSScriptRoot 'windows-artifact.ps1')

# The complete installed inventory of the Windows app besides vayun.exe. The
# desktop driver is a mode of that executable, so it has no file of its own.
$VayunWindowsResources = @(
    'LICENSE', 'NOTICE', 'THIRD_PARTY_LICENSES.txt', 'vayun-mcp.exe',
    'bridge/openskydive_bridge/providers.json', 'bridge/openskydive_bridge/vayun_speech.dll',
    'bridge/openskydive_bridge/vayun_vision.dll', 'bridge/windows-speech/lib/onnxruntime.dll',
    'bridge/windows-speech/lib/sherpa-onnx-c-api.dll'
)

# Inputs are the two shipping resource maps and the already verified desktop
# inventory. Construct one merge patch. An empty object would inherit files.
function New-VayunNativeBundlePatch([string]$Name, $Maps, [string[]]$Files) {
    if ($Name -cnotmatch '\Anative-runtime(?:-[0-9]{1,6})?\z' -or $Maps.Count -ne 2) {
        throw 'Invalid native package or Tauri resource maps.'
    }
    $Entries = [ordered]@{}
    foreach ($Map in $Maps) {
        if ($Map -isnot [Collections.IDictionary] -or !$Map.Count) { throw 'Expected a resource map.' }
        foreach ($Key in $Map.Keys) {
            if ($Key -isnot [string] -or !$Key) { throw 'Missing resource key.' }
            $Entries[$Key] = $null
        }
    }
    if ($Files.Length -ne 10 -or 'vayun.exe' -cnotin $Files -or 'vayun-mcp.exe' -cnotin $Files -or
        'THIRD_PARTY_LICENSES.txt' -cnotin $Files) { throw 'Incomplete native desktop inventory.' }

    $Destinations = [Collections.Generic.HashSet[string]]::new([StringComparer]::OrdinalIgnoreCase)
    foreach ($File in $Files) {
        if ($File -cnotmatch '\A[A-Za-z0-9_./-]+\z' -or $File -match '(^|/)(\.{0,2}|runtime|__pycache__|\.venv)(/|$)|\.(/|$)|python|\.py\w*$|\.zip$' -or
            (Test-VayunRetiredName $File) -or !$Destinations.Add($File)) { throw 'Invalid native desktop resource.' }
        if ($File -ceq 'vayun.exe') { continue }
        $Key = "../build/$Name/$File"
        if ($Entries.Contains($Key)) { throw 'The native resource overlaps an inherited key.' }
        $Entries[$Key] = $File
    }

    # The clean-machine candidate requires the OS WebView runtime. No legacy
    # upgrade cleanup, interpreter checks, downloads or pre-bundle build.
    return [ordered]@{
        # Tauri looks for a prior installation before the pre-install hook.
        # The qualification installer must never use the shipping uninstall key.
        productName = "Vayun Native QA $Name"
        identifier = "com.jirawatp.vayun.qa.$Name"
        mainBinaryName = 'vayun'
        build = [ordered]@{ beforeBuildCommand = $null; beforeBundleCommand = $null }
        bundle = [ordered]@{
            active = $true
            targets = @('nsis')
            resources = $Entries
            externalBin = @()
            createUpdaterArtifacts = $false
            windows = [ordered]@{
                webviewInstallMode = @{ type = 'skip' }
                nsis = [ordered]@{
                    installerHooks = 'windows/native-clean-machine.nsh'
                    installMode = 'currentUser'
                }
            }
        }
    }
}

# IsPathFullyQualified for Windows PowerShell 5.1 too: no path that depends on
# the current folder or drive.
function Test-VayunFullPath([string]$Path) {
    if ([IO.Path]::DirectorySeparatorChar -eq '\') { return $Path -match '\A(?:[A-Za-z]:[\\/]|[\\/]{2})' }
    return $Path.StartsWith('/', [StringComparison]::Ordinal)
}

# Validate the script Tauri actually passed to NSIS. Every definition, the one
# hook and each file directive must match. Paths from Tauri can contain "..".
# $Sources maps each installed name except vayun.exe to its reviewed source.
# Tauri writes the path of the hook as the disk spells it, while PowerShell
# keeps what the person typed. -AnyPathCase accepts that one difference.
function Assert-VayunInstallerScript([string[]]$Lines, [hashtable]$Definitions, [string]$HookPath, [Collections.IDictionary]$Sources, [switch]$AnyPathCase) {
    $PathCase = if ($AnyPathCase) { [StringComparison]::OrdinalIgnoreCase } else { [StringComparison]::Ordinal }
    $Expected = [Collections.Generic.HashSet[string]]::new([StringComparer]::Ordinal)
    [void]$Expected.Add('vayun.exe')
    foreach ($File in $Sources.Keys) {
        if (!$Expected.Add($File) -or (Test-VayunRetiredName $File)) { throw 'Invalid installer inventory.' }
    }
    $Definitions = $Definitions.Clone()
    $Known = @($Definitions.Keys)
    $Included = 0
    foreach ($Raw in $Lines) {
        $Line = $Raw.Trim()
        if ($Line -match '^!define\s+([A-Z0-9]+)\s+"([^"]+)"$' -and $Matches[1] -cin $Known) {
            $Key = $Matches[1]
            $Value = $Matches[2]
            $Same = if ($Key -eq 'MAINBINARYSRCPATH') { [string]::Equals($Definitions[$Key], [IO.Path]::GetFullPath($Value), $PathCase) }
                else { $Definitions[$Key] -ceq $Value }
            if (!$Same) { throw "Unexpected installer definition $Key" }
            $Definitions.Remove($Key)
        }
        if ($Line -match '^!include\s.*(native-clean-machine|installer-hooks)\.nsh') {
            if ($Line -notmatch '^!include\s+"([^"]+)"$' -or ![string]::Equals([IO.Path]::GetFullPath($Matches[1]), $HookPath, $PathCase)) {
                throw 'Wrong installer hook.'
            }
            $Included++
        }
        if ($Line -notmatch '^File\s') { continue }
        if ($Line -ceq 'File "${MAINBINARYSRCPATH}"') {
            $Destination = 'vayun.exe'
        } elseif ($Line -cmatch '^File /a "/oname=([^"]+)" "([^"]+)"$') {
            $Destination = $Matches[1].Replace('\','/')
            $Source = $Matches[2]
            if ($Destination -eq 'vayun.exe' -or !$Expected.Contains($Destination) -or
                !(Test-VayunFullPath $Source) -or
                ![string]::Equals([IO.Path]::GetFullPath($Source), [IO.Path]::GetFullPath($Sources[$Destination]), $PathCase)) {
                throw 'Unverified installer source or destination.'
            }
        } else { throw 'Unexpected NSIS file directive.' }
        if (!$Expected.Remove($Destination)) { throw 'Repeated installer entry.' }
    }
    if ($Expected.Count -or $Definitions.Count -or $Included -ne 1) { throw 'Incomplete native NSIS manifest.' }
}

# The clean-machine QA installer. It must keep its own product and uninstall
# key, and never run the shipping upgrade cleanup.
function Assert-VayunBundleManifest(
    [string[]]$Lines, [string]$Name, [string]$DesktopPath, [string]$HookPath,
    [string]$PackagePath, [string[]]$Files, [string]$Version
) {
    if (!$Version) { throw 'Missing application version.' }
    if ([IO.Path]::GetFileName($HookPath) -cne 'native-clean-machine.nsh') { throw 'Wrong qualification hook.' }
    $Sources = @{}
    foreach ($File in $Files) {
        if ($File -cne 'vayun.exe') { $Sources.Add($File, (Join-Path $PackagePath $File)) }
    }
    if ('vayun.exe' -cnotin $Files) { throw 'Incomplete native desktop inventory.' }
    Assert-VayunInstallerScript $Lines @{
        PRODUCTNAME = "Vayun Native QA $Name"
        BUNDLEID = "com.jirawatp.vayun.qa.$Name"
        VERSION = $Version
        MAINBINARYNAME = 'vayun'
        MAINBINARYSRCPATH = $DesktopPath
    } $HookPath $Sources
}

# The standard installer. It keeps the product name, identifier and hook of
# earlier releases, so an update finds the installation, settings and keys.
function Assert-VayunStandardManifest([string[]]$Lines, [string]$DesktopPath, [string]$HookPath, [Collections.IDictionary]$Sources, [string]$Version) {
    if (!$Version) { throw 'Missing application version.' }
    if ([IO.Path]::GetFileName($HookPath) -cne 'installer-hooks.nsh') { throw 'Wrong installer hook.' }
    if (Compare-Object $VayunWindowsResources @($Sources.Keys) -CaseSensitive) { throw 'Unexpected Windows installer inventory.' }
    Assert-VayunInstallerScript $Lines @{
        PRODUCTNAME = 'Vayun'
        BUNDLEID = 'com.jirawatp.vayun'
        VERSION = $Version
        MAINBINARYNAME = 'vayun'
        MAINBINARYSRCPATH = $DesktopPath
        INSTALLWEBVIEW2MODE = 'downloadBootstrapper'
    } $HookPath $Sources -AnyPathCase
}

# Resolve what Tauri will install from the configuration files it reads:
# installed name to reviewed source, in the order Tauri merges the maps.
function Get-VayunWindowsSources([string]$Root) {
    $Merged = [ordered]@{}
    foreach ($Suffix in '', '.windows', '.licenses', '.mcp-win', '.speech-libs-win', '.speech-win', '.vision-win') {
        $File = Join-Path $Root "src-tauri/tauri$Suffix.conf.json"
        $Map = ([IO.File]::ReadAllText($File) | ConvertFrom-Json).bundle.resources
        if ($Map -isnot [Management.Automation.PSCustomObject]) { throw "Expected a resource map in tauri$Suffix.conf.json." }
        foreach ($Entry in $Map.PSObject.Properties) {
            if ($null -eq $Entry.Value) { $Merged.Remove($Entry.Name) } else { $Merged[$Entry.Name] = $Entry.Value }
        }
    }
    $Sources = [ordered]@{}
    foreach ($Key in $Merged.Keys) {
        $Name = $Merged[$Key]
        if ($Name -cnotin $VayunWindowsResources -or $Sources.Contains($Name)) { throw "Unexpected Windows resource: $Key" }
        $Sources[$Name] = [IO.Path]::GetFullPath((Join-Path (Join-Path $Root 'src-tauri') $Key))
    }
    if ($Sources.Count -ne $VayunWindowsResources.Count) { throw 'Incomplete Windows resource configuration.' }
    return $Sources
}

# Tauri copies resources into the target folder and never removes one. Set
# what earlier builds left there aside, such as an interpreter or a C# driver.
# Rename whole entries. Never delete, follow a link or read their contents.
function Move-VayunRetiredResources([string]$Root) {
    $Bridge = $Root
    foreach ($Part in 'src-tauri', 'target', 'release', 'bridge') {
        $Bridge = Join-Path $Bridge $Part
        $Item = Get-Item -LiteralPath $Bridge -Force -ErrorAction SilentlyContinue
        if (!$Item) { return }
        if (!$Item.PSIsContainer -or $Item.Attributes -band [IO.FileAttributes]::ReparsePoint) {
            throw "Refusing to clean a redirected build resource directory: $Bridge"
        }
    }
    $Files = @($VayunWindowsResources | Where-Object { $_.StartsWith('bridge/', [StringComparison]::Ordinal) } |
        ForEach-Object { $_.Substring('bridge/'.Length) })
    $Folders = foreach ($File in $Files) {
        while ($File.Contains('/')) { $File = $File.Substring(0, $File.LastIndexOf('/')); $File }
    }
    $Retired = @()
    $Pending = [Collections.Generic.Queue[string]]::new()
    $Pending.Enqueue('')
    while ($Pending.Count) {
        $Folder = $Pending.Dequeue()
        foreach ($Entry in Get-ChildItem -Force -LiteralPath (Join-Path $Bridge $Folder)) {
            $Name = if ($Folder) { "$Folder/$($Entry.Name)" } else { $Entry.Name }
            if ($Entry.Attributes -band [IO.FileAttributes]::ReparsePoint) { throw "Refusing to move a redirected build resource: $Name" }
            if ($Entry.PSIsContainer -and $Name -cin $Folders) { $Pending.Enqueue($Name) }
            elseif ($Entry.PSIsContainer -or $Name -cnotin $Files) { $Retired += $Name }
        }
    }
    if (!$Retired) { return }
    $Archive = Join-Path $Root "build/retired/bridge-$([guid]::NewGuid().ToString('N'))"
    New-Item -ItemType Directory -Path $Archive | Out-Null
    foreach ($Name in $Retired) {
        $Target = Join-Path $Archive $Name
        [void][IO.Directory]::CreateDirectory([IO.Path]::GetDirectoryName($Target))
        [IO.Directory]::Move((Join-Path $Bridge $Name), $Target)
    }
    Write-Host "Moved $($Retired.Count) entries of earlier builds to $Archive. Delete that folder when you do not need them."
}
