# The source of the two native speech libraries in the Windows app. Dot-source
# from provision-windows-native-deps.ps1. Nothing from the wheel is ever run.
$VayunSpeechWheel = @{
    # sherpa-onnx-core 2.0.4, Windows x64, as published on PyPI.
    Url = 'https://files.pythonhosted.org/packages/17/1c/c257f40d17c228c627961f7d65fbb2aa4397c7393cb6779b99eeb32f9947/sherpa_onnx_core-2.0.4-py3-none-win_amd64.whl'
    Size = 18346926
    Sha256 = 'c4ae7a06bedc35b52f1278c2dbddd5d33758ae0573a11357bcf87577c8502574'
}
$VayunSpeechFiles = [ordered]@{
    'windows-speech/lib/onnxruntime.dll' = @('sherpa_onnx/lib/onnxruntime.dll', 17799168, '7f66f939a881baf4f46a2216496798edf4a1429878b646d12674aa62f27d8a25')
    'windows-speech/lib/sherpa-onnx-c-api.dll' = @('sherpa_onnx/lib/sherpa-onnx-c-api.dll', 5864960, 'ed3560d8abd22766f97c873c00e51701fa92be2a2b9a20646e21a8cde681fb6a')
}

if ($PSVersionTable.PSVersion.Major -lt 6) {
    # Windows PowerShell 5.1 does not load these parts of .NET by itself.
    Add-Type -AssemblyName System.Net.Http, System.IO.Compression
}

function Get-VayunBytesHash([byte[]]$Bytes) {
    $Sha = [Security.Cryptography.SHA256]::Create()
    try { return [BitConverter]::ToString($Sha.ComputeHash($Bytes)).Replace('-', '').ToLowerInvariant() } finally { $Sha.Dispose() }
}

function Assert-VayunPinnedBytes([byte[]]$Bytes, [int]$Size, [string]$Sha256, [string]$What) {
    if ($Bytes.Length -ne $Size -or (Get-VayunBytesHash $Bytes) -cne $Sha256) {
        throw "$What differs from the pinned version."
    }
}

# One GET without cookies, credentials or an identifying header. The system
# proxy settings and certificate checks apply. A redirect is refused, and the
# client stops reading past the pinned size.
function Receive-VayunPinnedFile([string]$Url, [int]$Size, [string]$Sha256) {
    if (!$Url.StartsWith('https://files.pythonhosted.org/packages/', [StringComparison]::Ordinal)) {
        throw 'Expected a pinned HTTPS download address.'
    }
    if ($PSVersionTable.PSVersion.Major -lt 6 -and [int][Net.ServicePointManager]::SecurityProtocol -ne 0) {
        # 0 leaves the choice to Windows. An older explicit list can lack TLS 1.2.
        [Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12
    }
    $Handler = [Net.Http.HttpClientHandler]::new()
    $Handler.AllowAutoRedirect = $false
    $Handler.UseCookies = $false
    $Client = [Net.Http.HttpClient]::new($Handler)
    try {
        $Client.Timeout = [TimeSpan]::FromMinutes(10)
        $Client.MaxResponseContentBufferSize = $Size
        $Response = $Client.GetAsync($Url).GetAwaiter().GetResult()
        try {
            if ([int]$Response.StatusCode -ne 200) { throw "The speech library download answered $([int]$Response.StatusCode)." }
            $Bytes = $Response.Content.ReadAsByteArrayAsync().GetAwaiter().GetResult()
        } finally { $Response.Dispose() }
    } finally { $Client.Dispose() }
    Assert-VayunPinnedBytes $Bytes $Size $Sha256 'The downloaded speech library wheel'
    return ,$Bytes
}

# Read only the named entries of an already verified wheel into memory. A wheel
# never chooses a destination, so no entry name becomes a path here.
function Read-VayunWheelFiles([byte[]]$Wheel, $Files) {
    $Found = @{}
    $Stream = [IO.MemoryStream]::new($Wheel, $false)
    try {
        $Archive = [IO.Compression.ZipArchive]::new($Stream, [IO.Compression.ZipArchiveMode]::Read)
        try {
            foreach ($Key in $Files.Keys) {
                $Name, $Size, $Sha256 = $Files[$Key]
                $Entries = @($Archive.Entries | Where-Object { $_.FullName -ceq $Name })
                if ($Entries.Count -ne 1) { throw "Missing or repeated speech library $Name" }
                # Never trust the declared length. Stop one byte past the pin.
                $Bytes = [byte[]]::new($Size + 1)
                $Length = 0
                $Reader = $Entries[0].Open()
                try {
                    while ($Length -lt $Bytes.Length -and ($Read = $Reader.Read($Bytes, $Length, $Bytes.Length - $Length)) -gt 0) {
                        $Length += $Read
                    }
                } finally { $Reader.Dispose() }
                if ($Length -ne $Size) { throw "The speech library $Name differs from the pinned version." }
                [Array]::Resize([ref]$Bytes, $Size)
                Assert-VayunPinnedBytes $Bytes $Size $Sha256 "The speech library $Name"
                $Found[$Key] = $Bytes
            }
        } finally { $Archive.Dispose() }
    } finally { $Stream.Dispose() }
    return $Found
}
