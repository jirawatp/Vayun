# Shared Windows release checks. Inspect bytes only, never start the executable.

# Names used by the retired interpreter, its two Rust libraries and both C#
# programs. The closed inventories refuse any extra file. This list names what
# must never return.
function Test-VayunRetiredName([string]$Name) {
    return $Name -match '(^|[/\\])(runtime|\.venv|__pycache__|windows-driver|screen-stream-win)([/\\]|$)' -or
        $Name -match 'python|\.py\w*$|\.(zip|cs)$|\.exe\.config$' -or
        $Name -match '(^|[/\\])(computer-use-|Interop\.)[^/\\]*$|(^|[/\\])(vayun-screen-stream\.exe|vayun_(speech|vision)\.dll)$'
}

# Accept x64 PE32+ machine code only. Every managed program and each C#
# interop assembly carries a CLR header in data directory 14.
function Assert-VayunNativeImage([byte[]]$Bytes) {
    if ($Bytes.Length -lt 90) { throw 'Expected an x64 PE application.' }
    $Offset = [BitConverter]::ToInt32($Bytes, 60)
    if ([BitConverter]::ToUInt16($Bytes, 0) -ne 0x5A4D -or $Offset -lt 64 -or
        $Offset -gt ($Bytes.Length - 256) -or [BitConverter]::ToInt32($Bytes, $Offset) -ne 0x4550 -or
        [BitConverter]::ToUInt16($Bytes, $Offset + 4) -ne 0x8664 -or
        [BitConverter]::ToUInt16($Bytes, $Offset + 24) -ne 0x20B) { throw 'Expected an x64 PE application.' }
    if ([BitConverter]::ToUInt32($Bytes, $Offset + 132) -gt 14 -and
        [BitConverter]::ToUInt64($Bytes, $Offset + 248) -ne 0) { throw 'A managed .NET image cannot be packaged.' }
}

# The mode switches of the desktop driver. Only a Windows build has them, and
# vayun.exe starts itself with each of them.
$VayunDesktopMarkers = @('--desktop-driver', '--desktop-stream')

# The Demo is built from the same sources and can hold the switches above as well.
$VayunDemoMarker = 'VAYUN_PORTABLE_RUST_DEMO'

# Files, modules and variables that only a program for the retired Python worker
# or C# driver has to name. No shipped program has a use for any of them.
$VayunRetiredReferences = @(
    'python.exe', 'pythonw.exe', 'python312', 'pyvenv.cfg', 'site-packages',
    'openskydive_bridge/__main__', 'openskydive_bridge.__main__', 'openskydive_bridge.doctor',
    'openskydive_bridge.runtime_probe', 'openskydive_bridge.voice_models', 'PYTHONUNBUFFERED', 'PYTHONNOUSERSITE',
    'windows-driver', 'computer-use-driver', 'computer-use-capture', 'computer-use-child-session',
    'Interop.NativeUIA', 'screen-stream-win', 'vayun-screen-stream', 'vayun_speech.dll', 'vayun_vision.dll'
)

# What Cargo reports for the desktop program: the release exe itself, without a
# feature that turns it into the demo, a profiler or a partial test build.
function Test-VayunDesktopArtifact($Artifact, [string]$Desktop) {
    return $Artifact.executable -eq $Desktop -and $Artifact.profile.test -eq $false -and
        !@($Artifact.features | Where-Object { $_ -cne 'default' }).Count
}

# -Desktop marks vayun.exe. It has to hold its own driver, so an app built for
# the old worker cannot take its place even without one of the names above.
function Assert-VayunExecutable([string]$Path, [switch]$AllowProfiler, [switch]$Desktop) {
    $Bytes = [IO.File]::ReadAllBytes($Path)
    Assert-VayunNativeImage $Bytes

    # One character per byte preserves unaligned UTF-16LE strings in binary data.
    $Latin = [Text.Encoding]::GetEncoding(28591)
    $Text = $Latin.GetString($Bytes)
    if (!$AllowProfiler -and $Text.Contains('VAYUN_MCP_PROFILE')) { throw 'A profiling binary cannot be packaged.' }
    foreach ($Marker in $VayunDesktopMarkers) {
        if ($Desktop -and !$Text.Contains($Marker)) { throw "The app does not hold its desktop driver: $Marker" }
    }
    if ($Desktop -and $Text.Contains($VayunDemoMarker)) { throw 'The offline Demo cannot take the place of the app.' }
    # Fold the case once. Ignoring it in every search takes several times as long.
    $Folded = $Text.ToLowerInvariant()
    foreach ($Name in $VayunRetiredReferences) {
        foreach ($Form in @($Name, $Name.Replace('/', '\') | Select-Object -Unique)) {
            foreach ($Encoding in [Text.Encoding]::UTF8, [Text.Encoding]::Unicode) {
                if ($Folded.Contains($Latin.GetString($Encoding.GetBytes($Form.ToLowerInvariant())))) {
                    throw "Application refers to the retired Python or C# runtime: $Name"
                }
            }
        }
    }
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

# Cargo writes its messages in UTF-8. PowerShell decodes the output of a program
# with the encoding of the console, which garbles a checkout path in Thai or
# Chinese letters. Returns the earlier encoding, to set it again afterwards.
function Set-VayunOutputEncoding([Text.Encoding]$Encoding = [Text.UTF8Encoding]::new($false)) {
    $Before = [Console]::OutputEncoding
    # A host without a console can refuse. The path check then still fails closed.
    try { [Console]::OutputEncoding = $Encoding } catch { Write-Verbose "Kept the console encoding: $($_.Exception.Message)" }
    return $Before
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
