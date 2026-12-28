# Shared by the two Windows entry points. Supplying any native parameter
# selects that parameter set, even -NativeRuntime:$false. Never fall back.
function Get-VayunNativeStageArgs {
    [CmdletBinding()]
    param([switch]$NativeRuntime, [string]$Name, [string]$DepsName, [switch]$BuildInputs, [switch]$FromStage)
    if ($PSVersionTable.PSVersion.Major -lt 7) { throw 'Use PowerShell 7.' }
    if (!$NativeRuntime -or $Name -cnotmatch '\Anative-runtime-[0-9]{1,6}\z' -or
        $DepsName -cnotmatch '\Anative-deps-[0-9]{1,6}\z') {
        throw 'Specify -NativeRuntime, a numbered -Name and a reviewed -DepsName.'
    }
    if ($BuildInputs -and $FromStage) { throw 'An existing stage cannot rebuild its inputs.' }
    return @{ Name = $Name; DepsName = $DepsName }
}

# The desktop comes from Cargo, the installer from Tauri. Check their common
# version against the frontend too, including when packaging a prior stage.
function Get-VayunNativeVersion([string]$Root) {
    $Source = @{}
    foreach ($Path in 'package.json', 'src-tauri/tauri.conf.json', 'src-tauri/tauri.windows.conf.json',
            'src-tauri/tauri.native-runtime.conf.json', 'src-tauri/Cargo.toml') {
        $File = Join-Path $Root $Path
        Assert-VayunPlainPath $File
        $Source[$Path] = [IO.File]::ReadAllText($File)
    }
    $AppVersion = ($Source['src-tauri/tauri.conf.json'] | ConvertFrom-Json).version
    $Package = [regex]::Match($Source['src-tauri/Cargo.toml'], '(?ms)^\[package\]\s*(.*?)(?=^\[|\z)')
    $CargoVersion = [regex]::Match($Package.Groups[1].Value, '(?m)^version\s*=\s*"([^"]+)"\s*$').Groups[1].Value
    if ($AppVersion -isnot [string] -or !$AppVersion -or $CargoVersion -cne $AppVersion -or
        ($Source['package.json'] | ConvertFrom-Json).version -cne $AppVersion) {
        throw 'The Tauri, Cargo and frontend application versions must agree.'
    }
    foreach ($Path in 'src-tauri/tauri.windows.conf.json', 'src-tauri/tauri.native-runtime.conf.json') {
        if ('version' -in ($Source[$Path] | ConvertFrom-Json).PSObject.Properties.Name) {
            throw 'A Windows overlay cannot override the application version.'
        }
    }
    return $AppVersion
}

function Assert-VayunNativeProductVersion([string]$Expected, [string]$ProductVersion) {
    if (!$Expected -or ($ProductVersion -cne $Expected -and $ProductVersion -cne "$Expected.0")) {
        throw 'The staged desktop version differs from the current application version.'
    }
}
