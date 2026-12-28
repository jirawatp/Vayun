# Read-only checks. Use reviewed source texts and a synthetic list of graph
# entries. Never run Cargo, open a DLL or reference an installed runtime.
$ErrorActionPreference = 'Stop'
$Scripts = Split-Path -Parent $PSScriptRoot
$Checkout = Split-Path -Parent $Scripts
. (Join-Path $Scripts 'windows-native-notices.ps1')
. (Join-Path $Scripts 'windows-native-library-notices.ps1')

$Pins = @{
    'bridge/windows-driver/manifest.json' = '8bbd582b1c9f7fac3af8e4daa5f7b75c3b3786060c23fa48a80d8c09a80b7211'
    'bridge/windows-speech/lib/onnxruntime.dll' = '7f66f939a881baf4f46a2216496798edf4a1429878b646d12674aa62f27d8a25'
    'bridge/windows-speech/lib/sherpa-onnx-c-api.dll' = 'ed3560d8abd22766f97c873c00e51701fa92be2a2b9a20646e21a8cde681fb6a'
}
$Labels = @(
    'itoa 1.0.19', 'memchr 2.8.4', 'proc-macro2 1.0.107', 'quote 1.0.47',
    'serde 1.0.230', 'serde_core 1.0.230', 'serde_derive 1.0.230', 'serde_json 1.0.157',
    'syn 3.0.10', 'unicode-ident 1.0.27', 'windows-link 0.101.0', 'windows-sys 0.101.0',
    'zmij 1.0.23', 'vayun-vision 0.1.0'
)
$Linked = @($Labels | ForEach-Object { [pscustomobject]@{ Label = $_ } })
$List = ConvertFrom-VayunNoticeJson (Read-VayunNoticeText (Join-Path $Scripts 'adapted-code.json'))
$Section = Get-VayunNativeLibraryNotices $Checkout $Pins $Linked $List
$Notices = New-VayunNativeNoticeText $Checkout @() @() $List $Section
foreach ($Text in 'Additional native Windows components', 'openjiuwen-computeruse 0.0.1 (Apache-2.0)',
    'OPEN_SOURCE_SOFTWARE_NOTICE.md:', 'Interop.NativeUIA.dll', 'sherpa-onnx-core 2.0.4 (Apache-2.0)',
    'ONNX Runtime 1.28.2 (MIT)', 'Copyright (c) Microsoft Corporation', 'ThirdPartyNotices.txt:',
    'THIRD PARTY SOFTWARE NOTICES AND INFORMATION', 'native/vision/src/pointer.rs',
    'src-tauri/src/native_agent/locator/tokenizer.rs', 'Unicode Character Database', 'OpenCC 1.4.2') {
    if (!$Notices.Contains($Text)) { throw "Missing native notice for $Text" }
}
if ($Notices -match 'Python packages in the agent runtime|bridge/runtime/Lib/|gui_actor(_mlx|_torch)?\.py') {
    throw 'Compatibility-only entries in isolated native notices.'
}

function Assert-VayunNativeLibraryRejection([scriptblock]$Operation, [string]$Reason) {
    try {
        $null = & $Operation
    } catch {
        if (!$_.Exception.Message.Contains($Reason)) { throw }
        return
    }
    throw 'Unreviewed dependency was accepted.'
}

foreach ($Key in $Pins.Keys) {
    $Changed = $Pins.Clone()
    $Changed[$Key] = 'f' * 64
    Assert-VayunNativeLibraryRejection {
        Get-VayunNativeLibraryNotices $Checkout $Changed $Linked $List
    } 'require the reviewed Windows driver'
}
$Missing = @($Linked | Where-Object { $_.Label -ne 'windows-link 0.101.0' })
Assert-VayunNativeLibraryRejection {
    Get-VayunNativeLibraryNotices $Checkout $Pins $Missing $List
} 'Missing desktop notice for native library dependency windows-link 0.101.0'
$Incomplete = @($List | Where-Object { $_['name'] -ne 'GUI-Actor' })
Assert-VayunNativeLibraryRejection {
    Get-VayunNativeLibraryNotices $Checkout $Pins $Linked $Incomplete
} 'Missing or repeated native attribution'
$ChangedList = ConvertFrom-VayunNoticeJson (Read-VayunNoticeText (Join-Path $Scripts 'adapted-code.json'))
foreach ($Entry in $ChangedList) {
    if ($Entry['name'] -ceq 'GUI-Actor') { $Entry['license'] = 'Apache-2.0' }
}
Assert-VayunNativeLibraryRejection {
    Get-VayunNativeLibraryNotices $Checkout $Pins $Linked $ChangedList
} 'Review changed native attribution'
Assert-VayunNativeLibraryRejection {
    Read-VayunReviewedText $Checkout 'LICENSE' ('0' * 64)
} 'Review native notices for changed input'
Write-Output 'Native Windows library notice checks passed.'
