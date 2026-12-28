# Extra notices for the isolated desktop package only. The portable demo
# ships none of these binaries. Use the reviewed input hashes, never a
# compatibility runtime or a file named by a dependency manifest.
function Read-VayunReviewedText([string]$Root, [string]$Name, [string]$Pin) {
    $Text = (Read-VayunNoticeText (Resolve-VayunNoticeChild $Root $Name)).Trim()
    $Sha = [Security.Cryptography.SHA256]::Create()
    try {
        $Actual = [BitConverter]::ToString($Sha.ComputeHash([Text.Encoding]::UTF8.GetBytes($Text))).Replace('-', '')
    } finally {
        $Sha.Dispose()
    }
    if ($Actual -ne $Pin) { throw "Review native notices for changed input $Name" }
    return $Text
}

function Assert-VayunNativeCrateCoverage([string]$Root, $Crates) {
    # Both cdylibs are built separately. Their current dependency versions are
    # already in the desktop's linked graph. Check the graph and registry
    # checksums rather than running two more Cargo processes.
    $Labels = [Collections.Generic.HashSet[string]]::new([StringComparer]::Ordinal)
    foreach ($Crate in $Crates) { [void]$Labels.Add($Crate.Label) }
    $Desktop = Read-VayunNoticeText (Resolve-VayunNoticeChild $Root 'src-tauri/Cargo.lock')
    $Speech = Read-VayunReviewedText $Root 'native/speech/Cargo.lock' 'ec1f2e4fbe904128462fc2dc8fd59432f104ced7c9f6358ca416e4228d7b7aac'
    $Vision = Read-VayunReviewedText $Root 'native/vision/Cargo.lock' '1811f2f819fef97f834a0ec3156dc470bc83ec82e0b264f63db64dc2a83a4dbb'
    $Count = 0
    foreach ($Lock in $Speech, $Vision) {
        $Records = [regex]::Matches($Lock, '(?m)^\[\[package\]\]\nname = "([^"\n]+)"\nversion = "([^"\n]+)"(?:\nsource = "[^"\n]+"\nchecksum = "[0-9a-f]{64}")?$')
        foreach ($Record in $Records) {
            $Label = $Record.Groups[1].Value + ' ' + $Record.Groups[2].Value
            if ($Label -ceq 'vayun-speech 0.1.0') { continue }
            if (!$Labels.Contains($Label) -or !$Desktop.Contains($Record.Value)) {
                throw "Missing desktop notice for native library dependency $Label"
            }
            $Count++
        }
    }
    if ($Count -ne 14) { throw 'Unexpected native library dependency inventory.' }
}

function Get-VayunNativeLibraryNotices([string]$Root, $Assets, $Crates, $Adapted) {
    # The packager also checks every helper against this exact driver manifest.
    # The DLL versions and attribution below apply only to this dependency set.
    if ($Assets['bridge/windows-driver/manifest.json'] -ne '8bbd582b1c9f7fac3af8e4daa5f7b75c3b3786060c23fa48a80d8c09a80b7211' -or
        $Assets['bridge/windows-speech/lib/onnxruntime.dll'] -ne '7f66f939a881baf4f46a2216496798edf4a1429878b646d12674aa62f27d8a25' -or
        $Assets['bridge/windows-speech/lib/sherpa-onnx-c-api.dll'] -ne 'ed3560d8abd22766f97c873c00e51701fa92be2a2b9a20646e21a8cde681fb6a') {
        throw 'Native notices require the reviewed Windows driver and speech libraries.'
    }
    $Revision = 'a42ba925ad758566959737faf4af3d5f4f3e957c'
    $Ref = (Read-VayunNoticeText (Resolve-VayunNoticeChild $Root 'scripts/computer-use.ref')) -split "`n"
    if ((($Ref -cmatch '^ref=') -join '') -cne "ref=$Revision" -or
        (($Ref -cmatch '^repo=') -join '') -cne 'repo=https://github.com/openJiuwen-ai/computer-use') {
        throw 'Review the new Windows driver source and licence.'
    }
    Assert-VayunNativeCrateCoverage $Root $Crates

    # This build redistributes only the native ports. Keep every other adapted
    # entry and validate the remaining source attribution in the common renderer.
    $Required = @{
        'GUI-Actor' = @('MIT', 'https://github.com/microsoft/GUI-Actor')
        'OpenCC 1.4.2 conversion data' = @('Apache-2.0', 'https://github.com/BYVoid/OpenCC')
        'Unicode Character Database 15.0.0' = @('Unicode-3.0', 'https://www.unicode.org/Public/15.0.0/ucd/')
        'openJiuwen computer-use Windows driver' = @('Apache-2.0', 'https://github.com/openJiuwen-ai/computer-use')
    }
    foreach ($Name in $Required.Keys) {
        $Items = @($Adapted | Where-Object { $_['name'] -ceq $Name })
        if ($Items.Count -ne 1) { throw "Missing or repeated native attribution for $Name" }
        if ($Items[0]['license'] -cne $Required[$Name][0] -or $Items[0]['source'] -cne $Required[$Name][1]) {
            throw "Review changed native attribution for $Name"
        }
    }
    foreach ($Entry in $Adapted) {
        if ($Entry['name'] -ceq 'GUI-Actor') {
            $Legacy = @('bridge/openskydive_bridge/gui_actor.py', 'bridge/openskydive_bridge/gui_actor_mlx.py',
                        'bridge/openskydive_bridge/gui_actor_torch.py')
            $Entry['files'] = @($Entry['files'] | Where-Object { $_ -cnotin $Legacy })
            foreach ($File in 'native/vision/src/locator.rs', 'native/vision/src/pointer.rs', 'src-tauri/src/native_agent/locator/tokenizer.rs') {
                if ($File -cnotin $Entry['files']) { throw "Missing native GUI-Actor attribution for $File" }
            }
        }
        if ($Entry['files'] -match '\.py[a-z0-9]*$') {
            throw 'Review unexpected interpreter source in native asset notices.'
        }
    }

    # Normalized LICENSE matches the original driver and sherpa-onnx 2.0.4
    # licences. Preserve the driver's own OSS notice even though its upstream
    # project also describes other optional distributions.
    $Apache = Read-VayunReviewedText $Root 'LICENSE' '283ea6cc2997a1a70da0049e09adf9317bb60ca1b51279b65196b83a69e1996b'
    $Driver = Read-VayunReviewedText $Root 'scripts/windows-native-licenses/openjiuwen-computeruse-0.0.1.txt' '1c815816e23432e42afc710c04f89ebc3adafe4715d3fca1735984f044f6268f'
    $OnnxLicense = Read-VayunReviewedText $Root 'scripts/windows-native-licenses/onnxruntime-1.28.2-LICENSE.txt' 'e9861036987ef519430f50a43532184b9fa0889cb6b3a0102acf7651181e8575'
    $OnnxNotices = Read-VayunReviewedText $Root 'scripts/windows-native-licenses/onnxruntime-1.28.2-ThirdPartyNotices.txt' 'c4fcfa1b48ff5d5b8b269a7d016e491c029d737f362e4d402947cf2514008e5d'
    $Bar = '=' * 78
    $Rule = '-' * 78
    return @(
        $Bar, 'Additional native Windows components', $Bar, '',
        $Rule, 'openjiuwen-computeruse 0.0.1 (Apache-2.0)', '',
        'Copyright (c) Huawei Technologies Co., Ltd. 2026. All rights reserved.',
        "Source: https://github.com/openJiuwen-ai/computer-use/tree/$Revision",
        'Vayun applies its Windows driver patches and distributes the driver,',
        'capture and child session helpers with the generated Interop.NativeUIA.dll.',
        'The following upstream notice covers the wider openJiuwen project.', '',
        'OPEN_SOURCE_SOFTWARE_NOTICE.md:', '', $Driver, '',
        $Rule, 'sherpa-onnx-core 2.0.4 (Apache-2.0)', '',
        'Copyright: The sherpa-onnx development team',
        'Source: https://github.com/k2-fsa/sherpa-onnx',
        'Native library: sherpa-onnx-c-api.dll', '',
        'Apache-2.0 licence for openjiuwen-computeruse and sherpa-onnx-core:', '', $Apache, '',
        $Rule, 'ONNX Runtime 1.28.2 (MIT)', '',
        'Source: https://github.com/microsoft/onnxruntime/tree/v1.28.2',
        'Native library: onnxruntime.dll from sherpa-onnx-core 2.0.4', '', $OnnxLicense, '',
        'ThirdPartyNotices.txt:', '', $OnnxNotices
    ) -join "`n"
}
