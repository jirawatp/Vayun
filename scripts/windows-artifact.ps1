# Shared Windows release checks. Inspect bytes only, never start the executable.
function Assert-VayunExecutable([string]$Path, [switch]$AllowProfiler) {
    $Bytes = [IO.File]::ReadAllBytes($Path)
    if ($Bytes.Length -lt 90) { throw 'Expected an x64 PE application.' }
    $Offset = [BitConverter]::ToInt32($Bytes, 60)
    if ([BitConverter]::ToUInt16($Bytes, 0) -ne 0x5A4D -or $Offset -lt 64 -or
        $Offset -gt ($Bytes.Length - 26) -or [BitConverter]::ToInt32($Bytes, $Offset) -ne 0x4550 -or
        [BitConverter]::ToUInt16($Bytes, $Offset + 4) -ne 0x8664 -or
        [BitConverter]::ToUInt16($Bytes, $Offset + 24) -ne 0x20B) { throw 'Expected an x64 PE application.' }

    # One character per byte preserves unaligned UTF-16LE strings in binary data.
    $Latin = [Text.Encoding]::GetEncoding(28591)
    $Text = $Latin.GetString($Bytes)
    if (!$AllowProfiler -and $Text.Contains('VAYUN_MCP_PROFILE')) { throw 'A profiling binary cannot be packaged.' }
    $Checkout = Split-Path -Parent $PSScriptRoot
    foreach ($Prefix in $HOME, $Checkout) {
        if ($Prefix -eq [IO.Path]::GetPathRoot($Prefix)) { continue }
        foreach ($Form in $Prefix.Replace('/', '\'), $Prefix.Replace('\', '/')) {
            foreach ($Encoding in [Text.Encoding]::UTF8, [Text.Encoding]::Unicode) {
                $Needle = $Latin.GetString($Encoding.GetBytes($Form))
                if ($Text.IndexOf($Needle, [StringComparison]::OrdinalIgnoreCase) -ge 0) {
                    throw 'Application contains a local build path.'
                }
            }
        }
    }
}

# Tauri applies the overlay after both resource maps. Empty objects would
# retain the desktop files, so require an empty array for each list.
function Get-VayunIsolatedConfig([string]$Path) {
    $ConfigText = Get-Content -LiteralPath $Path -Raw
    $Bundle = ($ConfigText | ConvertFrom-Json).bundle
    if ($Bundle.active -isnot [bool] -or $Bundle.active -or
        $Bundle.resources -isnot [array] -or $Bundle.resources.Length -or
        $Bundle.externalBin -isnot [array] -or $Bundle.externalBin.Length -or
        'nsis' -cnotin $Bundle.windows.PSObject.Properties.Name -or $null -ne $Bundle.windows.nsis -or
        $Bundle.windows.webviewInstallMode.type -cne 'skip') { throw 'Invalid native Tauri overlay.' }
    return $ConfigText
}
