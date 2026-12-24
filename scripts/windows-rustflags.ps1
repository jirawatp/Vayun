# Remap both dependencies in Cargo's registry and application sources.
function Get-VayunWindowsRustFlags {
    $Root = Split-Path -Parent $PSScriptRoot
    $Flags = @()
    if ($env:CARGO_ENCODED_RUSTFLAGS) {
        $Flags += $env:CARGO_ENCODED_RUSTFLAGS
    } elseif ($env:RUSTFLAGS) {
        $Flags += $env:RUSTFLAGS.Trim() -split '\s+'
    }
    # An encoded separator preserves spaces in the user's home and checkout names.
    $Flags += "--remap-path-prefix=$HOME=/build/home", "--remap-path-prefix=$Root=/build/vayun"
    return $Flags -join [char]31
}
