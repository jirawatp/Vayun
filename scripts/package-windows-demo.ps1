# Package an existing release under the Windows resource guard. Never build or start it.
[CmdletBinding()]
param([Parameter(Position=0)][string]$Destination)
$ErrorActionPreference = 'Stop'
. (Join-Path $PSScriptRoot 'windows-artifact.ps1')

function Test-VayunDemoMarker([byte[]]$Data) {
    # A build tag in mapped, initialized read-only data. This does not authenticate a binary.
    if ($Data.Length -lt 64 -or [BitConverter]::ToUInt16($Data, 0) -ne 0x5A4D) { return $false }
    $Pe = [long][BitConverter]::ToUInt32($Data, 60)
    if ($Pe -lt 64 -or $Pe + 24 -gt $Data.Length -or [BitConverter]::ToUInt32($Data, $Pe) -ne 0x4550) {
        return $false
    }
    $Count = [BitConverter]::ToUInt16($Data, $Pe + 6)
    $Header = [BitConverter]::ToUInt16($Data, $Pe + 20)
    $Flags = [BitConverter]::ToUInt16($Data, $Pe + 22)
    $Optional = $Pe + 24
    $Table = $Optional + $Header
    $End = $Table + 40 * $Count
    if ([BitConverter]::ToUInt16($Data, $Pe + 4) -ne 0x8664 -or ($Flags -band 0x2002) -ne 2 -or
        $Count -lt 1 -or $Count -gt 96 -or $Header -lt 112 -or $End -gt $Data.Length -or
        [BitConverter]::ToUInt16($Data, $Optional) -ne 0x20B) { return $false }
    $ImageSize = [BitConverter]::ToUInt32($Data, $Optional + 56)
    $Headers = [BitConverter]::ToUInt32($Data, $Optional + 60)
    if ($Headers -lt $End -or $Headers -gt $Data.Length) { return $false }
    $Marker = 'VAYUN_PORTABLE_RUST_DEMO_V1'
    for ($At = $Table; $At -lt $End; $At += 40) {
        $Kind = [long][BitConverter]::ToUInt32($Data, $At + 36)
        if (($Kind -band 0xE0000040L) -ne 0x40000040) { continue }
        $Virtual = [long][BitConverter]::ToUInt32($Data, $At + 8)
        $Address = [long][BitConverter]::ToUInt32($Data, $At + 12)
        $Size = [long][BitConverter]::ToUInt32($Data, $At + 16)
        $Offset = [long][BitConverter]::ToUInt32($Data, $At + 20)
        if ($Offset -lt $Headers -or $Offset + $Size -gt $Data.Length -or
            $Address -lt $Headers -or $Address + $Virtual -gt $ImageSize) { continue }
        $Text = [Text.Encoding]::ASCII.GetString($Data, $Offset, [Math]::Min($Size, $Virtual))
        $Found = $Text.IndexOf($Marker, [StringComparison]::Ordinal)
        if ($Found -lt 0) { continue }
        $Next = $Offset + $Found + $Marker.Length
        if ($Next -eq $Data.Length -or $Data[$Next] -lt 48 -or $Data[$Next] -gt 57) { return $true }
    }
    return $false
}

function Copy-VayunDemoRelease([string]$Release, [string]$Executable) {
    $Source = Join-Path $Release 'vayun-demo.exe'
    $Ordinary = Join-Path $Release 'vayun.exe'
    $Required = 'Build the dedicated Windows release binary vayun-demo.exe first.'
    if (![IO.File]::Exists($Source) -or
        ([IO.File]::GetAttributes($Source) -band [IO.FileAttributes]::ReparsePoint)) { throw $Required }
    # Cargo can hard-link its output to deps. Exclude an alias of the ordinary
    # release specifically. Windows denies a second open of the same file.
    $Reader = [IO.File]::Open($Source, [IO.FileMode]::Open, [IO.FileAccess]::Read, [IO.FileShare]::None)
    try {
        if ([IO.File]::Exists($Ordinary)) {
            try { [IO.File]::OpenRead($Ordinary).Dispose() } catch { throw $Required }
        }
        if ($Reader.Length -gt 128MB) { throw 'Oversized Windows Demo executable.' }
        $Writer = [IO.File]::Open($Executable, [IO.FileMode]::CreateNew, [IO.FileAccess]::Write)
        try { $Reader.CopyTo($Writer) } finally { $Writer.Dispose() }
    } finally {
        $Reader.Dispose()
    }
    if (!(Test-VayunDemoMarker ([IO.File]::ReadAllBytes($Executable)))) {
        throw 'Expected a Windows x64 executable built with VAYUN_PORTABLE_RUST_DEMO_V1.'
    }
    Assert-VayunExecutable $Executable
}

function Write-VayunDemoInstructions([string]$Stage) {
    $Launcher = @'
@echo off
setlocal DisableDelayedExpansion
start "" /d "%~dp0" "%~dp0vayun.exe"
'@
    $Instructions = @'
Vayun | วายุน

แตก ZIP ทั้งโฟลเดอร์ แล้วเปิด vayun.exe หรือ Start-Vayun-Demo.cmd
กด Ctrl+Shift+Space หรือเปิด Vayun จากไอคอนในถาดระบบ
พิมพ์ข้อความสมมติ เช่น “ส่งออกรายงานตัวอย่าง” เพื่อเล่นตัวอย่างเดิมทุกครั้ง
ลองอนุมัติหรือปฏิเสธการคลิกจำลองทีละขั้น กด Esc สองครั้งเพื่อหยุดงาน
ถ้าอนุมัติทั้งสองครั้งจะเห็น 4 ขั้น ถ้าปฏิเสธทั้งสองครั้งจะเห็น 2 ขั้น
ใช้เฉพาะข้อมูลสมมติ รุ่นนี้ไม่ต้องติดตั้ง Python หรือใส่ API key

Extract the whole archive and open vayun.exe or Start-Vayun-Demo.cmd.
Press Ctrl+Shift+Space or open Vayun from the system tray. Enter a made-up
task to play the same simulated export. Approve both simulated clicks for
four steps or skip both for two. Press Esc twice to stop a running demo.
Use synthetic text only. No Python installation or API key is required.
This Windows x64 development preview uses WebView2. It is unsigned.
'@
    $CrLf = [Environment]::NewLine
    [IO.File]::WriteAllText((Join-Path $Stage 'Start-Vayun-Demo.cmd'),
        ($Launcher -replace '\r?\n', $CrLf) + $CrLf, [Text.Encoding]::ASCII)
    [IO.File]::WriteAllText((Join-Path $Stage 'README.txt'),
        ($Instructions -replace '\r?\n', $CrLf) + $CrLf, [Text.UTF8Encoding]::new($true))
}

function Assert-VayunDemoDirectory([string]$Path) {
    $Folder = [IO.DirectoryInfo]::new($Path)
    while ($null -ne $Folder) {
        if (!$Folder.Exists -or ($Folder.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
            throw 'Expected an ordinary Windows Demo directory.'
        }
        $Folder = $Folder.Parent
    }
}

function Assert-VayunDemoInventory([string]$Stage) {
    $Files = 'vayun.exe','Start-Vayun-Demo.cmd','README.txt','LICENSE','NOTICE','THIRD_PARTY_LICENSES.txt'
    $Entries = @(Get-ChildItem -LiteralPath $Stage -Force)
    $Problem = 'The portable demo contains unexpected or incomplete files.'
    if ($Entries.Count -ne $Files.Count) { throw $Problem }
    foreach ($Entry in $Entries) {
        $Limit = if ($Entry.Name -ceq 'vayun.exe') { 128MB } else { 16MB }
        if ($Entry.Name -cnotin $Files -or $Entry.PSIsContainer -or $Entry.LinkType -or
            ($Entry.Attributes -band [IO.FileAttributes]::ReparsePoint) -or
            $Entry.Length -le 0 -or $Entry.Length -gt $Limit) { throw $Problem }
    }
    $Text = [IO.File]::ReadAllText((Join-Path $Stage 'THIRD_PARTY_LICENSES.txt'))
    if ($Text -cnotmatch '\AThird-party software in Vayun\r?\n' -or
        $Text.Contains('Python packages in the agent runtime (') -or
        $Text -cnotmatch '(?m)^Rust crates linked into the app \([1-9][0-9]*\)\r?$' -or
        $Text -cnotmatch "(?m)^npm packages bundled into the app's interface \([1-9][0-9]*\)\r?$") {
        throw 'Wrong licence notices for the Windows Demo.'
    }
}

function New-VayunDemoPackage([string]$Root, [string]$Destination) {
    if ([Environment]::OSVersion.Platform -ne [PlatformID]::Win32NT) { throw 'Build this preview on Windows.' }
    if ([string]::IsNullOrWhiteSpace($Destination)) { throw 'Specify a new folder for the preview.' }
    $Path = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($Destination)
    $Output = [IO.Path]::GetFullPath($Path).TrimEnd('\')
    $Parent = [IO.Path]::GetDirectoryName($Output)
    $Name = [IO.Path]::GetFileName($Output)
    if (!$Parent -or !$Name -or $Name.IndexOfAny([IO.Path]::GetInvalidFileNameChars()) -ge 0) {
        throw 'Specify a new folder for the preview.'
    }
    $Directory = [IO.Directory]::CreateDirectory($Parent)
    Assert-VayunDemoDirectory $Parent
    if ($Directory.GetFileSystemInfos($Name).Length) { throw 'Choose an unused destination for the portable demo.' }
    $Stage = [IO.Path]::GetFullPath([IO.Path]::Combine($Parent, '.vayun-demo-' + [Guid]::NewGuid().ToString('N')))
    if ([IO.Path]::GetDirectoryName($Stage) -cne $Parent) { throw 'Invalid Windows Demo staging path.' }
    New-Item -ItemType Directory -Path $Stage | Out-Null
    $Published = $false
    try {
        Assert-VayunDemoDirectory $Stage
        Copy-VayunDemoRelease (Join-Path $Root 'src-tauri/target/release') (Join-Path $Stage 'vayun.exe')
        Write-VayunDemoInstructions $Stage
        foreach ($File in 'LICENSE','NOTICE') {
            [IO.File]::Copy((Join-Path $Root $File), (Join-Path $Stage $File))
        }
        Write-VayunNativeNotices -Root $Root -OutFile (Join-Path $Stage 'THIRD_PARTY_LICENSES.txt')
        Assert-VayunDemoDirectory $Stage
        Assert-VayunDemoInventory $Stage
        [IO.Directory]::Move($Stage, $Output)
        $Published = $true
    } finally {
        if (!$Published -and [IO.Directory]::Exists($Stage)) {
            Assert-VayunDemoDirectory $Stage
            [IO.Directory]::Delete($Stage, $true)
        }
    }
    Write-Output "Scripted preview ready in $Output"
}

if ($MyInvocation.InvocationName -ne '.') {
    . (Join-Path $PSScriptRoot 'windows-native-notices.ps1')
    New-VayunDemoPackage -Root (Split-Path -Parent $PSScriptRoot) -Destination $Destination
}
