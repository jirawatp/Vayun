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
    if ($Files.Length -ne 17 -or 'vayun.exe' -cnotin $Files -or 'vayun-mcp.exe' -cnotin $Files -or
        'THIRD_PARTY_LICENSES.txt' -cnotin $Files) { throw 'Incomplete native desktop inventory.' }

    $Destinations = [Collections.Generic.HashSet[string]]::new([StringComparer]::OrdinalIgnoreCase)
    foreach ($File in $Files) {
        if ($File -cnotmatch '\A[A-Za-z0-9_./-]+\z' -or $File -match '(^|/)(\.{0,2}|runtime|__pycache__|\.venv)(/|$)|\.(/|$)|python|\.py\w*$|\.zip$' -or
            !$Destinations.Add($File)) { throw 'Invalid native desktop resource.' }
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

# Validate the inputs Tauri actually passed to NSIS, including stage identity
# and the exact file directives. Paths emitted by Tauri can contain "..".
function Assert-VayunBundleManifest(
    [string[]]$Lines, [string]$Name, [string]$DesktopPath, [string]$HookPath,
    [string]$PackagePath, [string[]]$Files, [string]$Version
) {
    if (!$Version) { throw 'Missing application version.' }
    $Expected = [Collections.Generic.HashSet[string]]::new([StringComparer]::Ordinal)
    foreach ($File in $Files) { [void]$Expected.Add($File) }
    $Definitions = @{
        PRODUCTNAME = "Vayun Native QA $Name"
        BUNDLEID = "com.jirawatp.vayun.qa.$Name"
        VERSION = $Version
        MAINBINARYNAME = 'vayun'
        MAINBINARYSRCPATH = $DesktopPath
    }
    $Included = 0
    foreach ($Raw in $Lines) {
        $Line = $Raw.Trim()
        if ($Line -match '^!define\s+(PRODUCTNAME|BUNDLEID|VERSION|MAINBINARYNAME|MAINBINARYSRCPATH)\s+"([^"]+)"$') {
            $Key = $Matches[1]
            $Value = $Matches[2]
            if ($Key -eq 'MAINBINARYSRCPATH') { $Value = [IO.Path]::GetFullPath($Value) }
            if ($Definitions[$Key] -cne $Value) { throw "Unexpected installer definition $Key" }
            $Definitions.Remove($Key)
        }
        if ($Line -match '^!include\s+"([^"]*native-clean-machine\.nsh)"$') {
            if ([IO.Path]::GetFullPath($Matches[1]) -cne $HookPath) { throw 'Wrong qualification hook.' }
            $Included++
        }
        if ($Line -match '^!include\s+.*installer-hooks\.nsh') { throw 'Compatibility hook in native installer.' }
        if ($Line -notmatch '^File\s') { continue }
        if ($Line -ceq 'File "${MAINBINARYSRCPATH}"') {
            $Destination = 'vayun.exe'
        } elseif ($Line -cmatch '^File /a "/oname=([^"]+)" "([^"]+)"$') {
            $Destination = $Matches[1].Replace('\','/')
            $Source = $Matches[2]
            if ($Destination -eq 'vayun.exe' -or !$Expected.Contains($Destination) -or
                ![IO.Path]::IsPathFullyQualified($Source) -or
                [IO.Path]::GetFullPath($Source) -cne [IO.Path]::GetFullPath((Join-Path $PackagePath $Destination))) {
                throw 'Unverified installer source or destination.'
            }
        } else { throw 'Unexpected NSIS file directive.' }
        if (!$Expected.Remove($Destination)) { throw 'Repeated installer entry.' }
    }
    if ($Expected.Count -or $Definitions.Count -or $Included -ne 1) { throw 'Incomplete native NSIS manifest.' }
}
