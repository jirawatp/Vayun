# Dot-source from the Windows packaging scripts. This is the single-target,
# no-Python variant of third_party_licenses.py. Cargo supplies the filtered
# dependency graph. No package managers, build steps or downloads are needed.

function ConvertFrom-VayunNoticeJson([string]$Text) {
    # The npm lock has an empty key for the project itself. Keep exact keys
    # and arrays, including an empty or one-element adapted-code list.
    if ($PSVersionTable.PSVersion.Major -ge 7) {
        return ,(ConvertFrom-Json -InputObject $Text -AsHashtable -NoEnumerate -ErrorAction Stop)
    }
    # Windows PowerShell 5.1 has neither -AsHashtable nor -NoEnumerate.
    [void][Reflection.Assembly]::Load('System.Web.Extensions, Version=4.0.0.0, Culture=neutral, PublicKeyToken=31bf3856ad364e35')
    $Reader = [System.Web.Script.Serialization.JavaScriptSerializer]::new()
    $Reader.MaxJsonLength = [int]::MaxValue
    return ,$Reader.DeserializeObject($Text)
}

function Read-VayunNoticeText([string]$Path) {
    if (![IO.File]::Exists($Path) -or ([IO.File]::GetAttributes($Path) -band [IO.FileAttributes]::ReparsePoint)) {
        throw "Missing or linked notice input: $Path"
    }
    $Text = [Text.UTF8Encoding]::new($false, $true).GetString([IO.File]::ReadAllBytes($Path))
    return $Text.Replace("`r`n", "`n").Replace("`r", "`n")
}

function Resolve-VayunNoticeChild([string]$Folder, [string]$Relative) {
    # Never read a network path, alternate stream or unrelated file from a
    # package lock or adapted-code entry. Check intermediate directories too.
    $Current = $Folder
    foreach ($Part in ($Relative -split '[/\\]')) {
        if (!$Part -or $Part -match '[:*?"<>|]|[. ]$' -or $Part -match '[\x00-\x1f]') {
            throw "Invalid notice input path: $Relative"
        }
        $Current = [IO.Path]::Combine($Current, $Part)
        if ([IO.File]::GetAttributes($Current) -band [IO.FileAttributes]::ReparsePoint) {
            throw "Linked notice input: $Relative"
        }
    }
    return $Current
}

function Get-VayunCargoNoticeMetadata([string]$Root, [switch]$NativeRuntime) {
    # Read UTF-8 directly, independent of the console code page. The working
    # directory is separate from the constant command line, even with spaces.
    $Process = [Diagnostics.Process]::new()
    try {
        $Process.StartInfo.FileName = (Get-Command -Name cargo.exe -CommandType Application -ErrorAction Stop).Source
        $Process.StartInfo.WorkingDirectory = $Root
        $Process.StartInfo.Arguments = 'metadata --format-version 1 --locked --offline --filter-platform x86_64-pc-windows-msvc --manifest-path src-tauri/Cargo.toml'
        if ($NativeRuntime) {
            # The app and the standalone launcher in one offline graph. The
            # target alone selects the crates of the agent and the voice, so
            # the portable Demo lists them too.
            $Process.StartInfo.Arguments += ' --features tauri/custom-protocol,mcp-launcher'
        }
        $Process.StartInfo.UseShellExecute = $false
        $Process.StartInfo.CreateNoWindow = $true
        $Process.StartInfo.RedirectStandardOutput = $true
        $Process.StartInfo.StandardOutputEncoding = [Text.UTF8Encoding]::new($false, $true)
        if (!$Process.Start()) { throw 'Could not start cargo metadata.' }
        $Text = $Process.StandardOutput.ReadToEnd()
        $Process.WaitForExit()
        if ($Process.ExitCode) { throw 'Offline cargo metadata failed. Check Cargo.lock and the local crate cache.' }
        return ConvertFrom-VayunNoticeJson $Text
    } finally {
        $Process.Dispose()
    }
}

function New-VayunNoticePackage($Manifest, [string]$Folder, $Authors, $Overrides, [string]$Declared) {
    $Name = $Manifest['name']
    $Version = $Manifest['version']
    if ($Name -isnot [string] -or !$Name -or $Version -isnot [string] -or !$Version) {
        throw "Invalid package name or version in $Folder"
    }
    $Files = [Collections.Generic.List[string]]::new()
    foreach ($Path in [IO.Directory]::EnumerateFiles($Folder)) {
        if ([IO.Path]::GetFileName($Path) -match '^(licen[cs]e|copying|copyright|notice|unlicense)' -and
            [IO.Path]::GetExtension($Path) -cne '.spdx') { $Files.Add($Path) }
    }
    $Files.Sort([StringComparer]::OrdinalIgnoreCase)
    if ($Declared) {
        $Relative = $Declared
        if ([IO.Path]::IsPathRooted($Relative)) {
            $Prefix = $Folder + [IO.Path]::DirectorySeparatorChar
            $Full = [IO.Path]::GetFullPath($Relative)
            if (!$Full.StartsWith($Prefix, [StringComparison]::OrdinalIgnoreCase)) {
                throw "Declared licence outside $Name"
            }
            $Relative = $Full.Substring($Prefix.Length)
        }
        $Path = Resolve-VayunNoticeChild $Folder $Relative
        if ($Path -notin $Files) { $Files.Add($Path) }
    }
    $License = $Manifest['license']
    if ($License -isnot [string]) { $License = '' }
    if (!$License -and $Declared) { $License = "see $Declared" }
    $Label = "$Name $Version"
    if ($Overrides.ContainsKey($Label)) { $License = $Overrides[$Label] }
    $Credit = $Authors -join ', '
    if (!$Credit) { $Credit = 'its authors' }
    return [pscustomobject]@{
        Name = $Name; Version = $Version; Label = $Label; License = $License; Credit = $Credit; Files = $Files
    }
}

function Get-VayunRustNoticePackages([string]$Root, $Overrides, [switch]$NativeRuntime) {
    $Manifest = Resolve-VayunNoticeChild $Root 'src-tauri/Cargo.toml'
    [void](Resolve-VayunNoticeChild $Root 'src-tauri/Cargo.lock')
    $Metadata = Get-VayunCargoNoticeMetadata $Root -NativeRuntime:$NativeRuntime
    $Packages = [Collections.Generic.Dictionary[string,object]]::new([StringComparer]::Ordinal)
    $Nodes = [Collections.Generic.Dictionary[string,object]]::new([StringComparer]::Ordinal)
    foreach ($Package in $Metadata['packages']) { $Packages.Add($Package['id'], $Package) }
    foreach ($Node in $Metadata['resolve']['nodes']) { $Nodes.Add($Node['id'], $Node) }
    $Members = $Metadata['workspace_members']
    if ($Members -isnot [array] -or !$Members.Length) { throw 'Missing Cargo workspace members.' }
    $Seen = [Collections.Generic.HashSet[string]]::new([StringComparer]::Ordinal)
    $Pending = [Collections.Generic.Stack[string]]::new()
    $Found = $false
    foreach ($Member in $Members) {
        if ($Packages.ContainsKey($Member) -and $Packages[$Member]['manifest_path'] -eq $Manifest) {
            $Found = $true
            if ($NativeRuntime) {
                if ('mcp-launcher' -cnotin $Nodes[$Member]['features']) {
                    throw 'Missing the MCP launcher in the Cargo notice graph.'
                }
            }
        }
        $Pending.Push($Member)
    }
    if (!$Found) { throw 'Cargo metadata does not describe the desktop manifest.' }
    $Linked = [Collections.Generic.HashSet[string]]::new([StringComparer]::Ordinal)
    while ($Pending.Count) {
        $Id = $Pending.Pop()
        if (!$Seen.Add($Id)) { continue }
        if (!$Nodes.ContainsKey($Id) -or !$Packages.ContainsKey($Id) -or $Nodes[$Id]['deps'] -isnot [array]) {
            throw "Incomplete Cargo dependency graph for $Id"
        }
        foreach ($Dep in $Nodes[$Id]['deps']) {
            if ($Dep['dep_kinds'] -isnot [array]) { throw "Missing dependency kinds for $Id" }
            foreach ($Kind in $Dep['dep_kinds']) {
                if (!$Kind.ContainsKey('kind')) { throw "Missing dependency kind for $Id" }
                if ($null -eq $Kind['kind']) { $Pending.Push($Dep['pkg']); break }
                if ($Kind['kind'] -cnotin 'dev', 'build') { throw "Unknown dependency kind for $Id" }
            }
        }
        if ($Id -cin $Members) { continue }
        $Package = $Packages[$Id]
        $Path = $Package['manifest_path']
        if (![IO.Path]::IsPathRooted($Path) -or $Path -match '^[/\\]{2}' -or
            [IO.Path]::GetFileName($Path) -cne 'Cargo.toml' -or ![IO.File]::Exists($Path)) {
            throw "Missing crate manifest for $Id"
        }
        [void]$Linked.Add([string]$Package['name'])
        New-VayunNoticePackage $Package ([IO.Path]::GetDirectoryName($Path)) $Package['authors'] $Overrides $Package['license_file']
    }
    # A graph for another system, or one read before these crates were linked,
    # would leave out the licences of what they bring.
    if ($NativeRuntime) {
        foreach ($Name in 'vayun-realtime', 'vayun-speech', 'vayun-vision', 'vayun-voice-session') {
            if (!$Linked.Contains($Name)) { throw "Missing $Name in the Cargo notice graph." }
        }
    }
}

function Get-VayunNodeNoticePackages([string]$Root, $Overrides) {
    $Lock = ConvertFrom-VayunNoticeJson (Read-VayunNoticeText (Join-Path $Root 'package-lock.json'))
    $Entries = $Lock['packages']
    if ($Entries -isnot [Collections.IDictionary] -or !$Entries.ContainsKey('')) { throw 'Missing npm lock packages.' }
    foreach ($Key in $Entries.Keys) {
        $Entry = $Entries[$Key]
        if ($Entry.ContainsKey('dev') -and $Entry['dev'] -isnot [bool]) { throw "Invalid dev flag for $Key" }
        if ($Key -and $Entry['dev']) { continue }
        $Folder = $Root
        if ($Key) {
            if ($Key -cnotmatch '\A(?:node_modules/(?:@[\w.-]+/)?[\w.-]+/)*node_modules/((?:@[\w.-]+/)?[\w.-]+)\z' -or $Entry['link']) {
                throw "Invalid npm package path: $Key"
            }
            $Name = $Matches[1]
            $Folder = Resolve-VayunNoticeChild $Root $Key
        }
        $Manifest = ConvertFrom-VayunNoticeJson (Read-VayunNoticeText (Join-Path $Folder 'package.json'))
        if (($Key -and $Name -cne $Manifest['name']) -or ($Entry['name'] -and $Entry['name'] -cne $Manifest['name']) -or
            !$Entry['version'] -or $Entry['version'] -cne $Manifest['version']) {
            throw "npm package.json does not match package-lock.json at '$Key'"
        }
        # Resolve normal dependencies from the nearest node_modules directory
        # up through hoisted entries. Missing or dev-only entries fail closed.
        $Deps = $Manifest['dependencies']
        $Locked = $Entry['dependencies']
        if ($null -eq $Deps) { $Deps = @{} }
        if ($null -eq $Locked) { $Locked = @{} }
        if ($Deps -isnot [Collections.IDictionary] -or $Locked -isnot [Collections.IDictionary] -or
            $Deps.Count -ne $Locked.Count) { throw "npm dependencies differ at '$Key'" }
        foreach ($Dep in $Deps.Keys) {
            if (!$Locked.ContainsKey($Dep) -or $Deps[$Dep] -cne $Locked[$Dep]) { throw "npm dependency differs: $Dep" }
            $Parent = $Key
            while ($true) {
                $Candidate = "node_modules/$Dep"
                if ($Parent) { $Candidate = "$Parent/$Candidate" }
                if ($Entries.ContainsKey($Candidate)) {
                    if ($Entries[$Candidate]['dev']) { throw "Production npm dependency marked dev: $Dep" }
                    break
                }
                if (!$Parent) { throw "Missing npm dependency: $Dep" }
                $Parent = $Parent -creplace '(^|/)node_modules/(?:@[^/]+/)?[^/]+$', ''
            }
        }
        if (!$Key) { continue }
        $Author = $Manifest['author']
        if ($Author -is [Collections.IDictionary]) { $Author = $Author['name'] }
        if ($Author -isnot [string]) { $Author = '' }
        New-VayunNoticePackage $Manifest $Folder $Author $Overrides ''
    }
}

function Get-VayunNoticeIdentifiers([string]$Expression) {
    $Tokens = @([regex]::Matches($Expression, '[A-Za-z0-9.+-]+') | ForEach-Object { $_.Value })
    $Exceptions = [Collections.Generic.HashSet[string]]::new([StringComparer]::Ordinal)
    for ($Index = 0; $Index + 1 -lt $Tokens.Length; $Index++) {
        if ($Tokens[$Index] -ceq 'WITH') { [void]$Exceptions.Add($Tokens[$Index + 1]) }
    }
    foreach ($Token in $Tokens) {
        if ($Token -cnotin 'AND', 'OR', 'WITH' -and !$Exceptions.Contains($Token)) { $Token }
    }
}

function New-VayunNativeNoticeText([string]$Root, $Crates, $Npm, $Adapted, [string]$LibraryText) {
    $Rule = '-' * 78
    $Bar = '=' * 78
    $Lines = [Collections.Generic.List[string]]::new()
    $Problems = [Collections.Generic.List[string]]::new()
    $Standard = [Collections.Generic.SortedSet[string]]::new([StringComparer]::Ordinal)
    $Texts = Resolve-VayunNoticeChild $Root 'scripts/license-texts'
    $Lines.AddRange([string[]]@(
        'Third-party software in Vayun', '',
        'Vayun includes the software listed below. Each entry names the package, its version and its',
        'licence, followed by the licence texts and notices it ships with.', ''
    ))
    $Sections = [ordered]@{
        'Rust crates linked into the app' = $Crates
        "npm packages bundled into the app's interface" = $Npm
    }
    foreach ($Title in $Sections.Keys) {
        # Ordinal name/version/path ordering matches the compatibility tool
        # regardless of the Windows collation settings. Keep duplicate packages.
        $Sorted = [Collections.Generic.SortedDictionary[string,object]]::new([StringComparer]::Ordinal)
        foreach ($Package in $Sections[$Title]) {
            $Paths = ($Package.Files -join [char]0).ToLowerInvariant()
            $Key = ($Package.Name.ToLowerInvariant(), $Package.Version, $Paths, $Sorted.Count) -join [char]0
            $Sorted.Add($Key, $Package)
        }
        $Lines.AddRange([string[]]@($Bar, "$Title ($($Sorted.Count))", $Bar, ''))
        foreach ($Package in $Sorted.Values) {
            $Label = $Package.Label
            $License = $Package.License
            if ($License -isnot [string] -or !$License.Trim()) {
                $Problems.Add("$($Label): no licence identifier")
                continue
            }
            $Lines.AddRange([string[]]@($Rule, "$Label ($License)", ''))
            if (!$Package.Files.Count) {
                $Missing = [Collections.Generic.List[string]]::new()
                $Identifiers = @(Get-VayunNoticeIdentifiers $License)
                if (!$Identifiers.Length) { $Problems.Add("$($Label): no licence identifier") }
                foreach ($Id in $Identifiers) {
                    if (![IO.File]::Exists([IO.Path]::Combine($Texts, "$Id.txt"))) { $Missing.Add($Id) }
                    [void]$Standard.Add($Id)
                }
                if ($Missing.Count) {
                    $Problems.Add("$($Label): no licence file and no standard text for $($Missing -join ', ')")
                }
                $Lines.Add("Copyright: $($Package.Credit)")
                $Lines.Add("Licence text: $License, under Standard licence texts at the end of this file.")
                $Lines.Add('')
            } else {
                foreach ($File in $Package.Files) {
                    $Lines.Add([IO.Path]::GetFileName($File) + ':')
                    $Lines.Add('')
                    $Lines.Add((Read-VayunNoticeText $File).Trim())
                    $Lines.Add('')
                }
            }
        }
    }
    if ($Adapted.Length) {
        $Lines.AddRange([string[]]@($Bar, "Code adapted into Vayun's own files ($($Adapted.Length))", $Bar, ''))
        $Sorted = [Collections.Generic.SortedDictionary[string,object]]::new([StringComparer]::Ordinal)
        foreach ($Entry in $Adapted) {
            foreach ($Field in 'name', 'license', 'copyright', 'source', 'what') {
                if ($Entry[$Field] -isnot [string] -or !$Entry[$Field].Trim()) { throw "Missing adapted-code $Field" }
            }
            $Sorted.Add($Entry['name'].ToLowerInvariant(), $Entry)
        }
        foreach ($Entry in $Sorted.Values) {
            $Name = $Entry['name']
            $License = $Entry['license']
            $Source = $Entry['source']
            $Files = $Entry['files']
            if ($Files -isnot [array] -or !$Files.Length) { throw "Missing adapted files for $Name" }
            if ($License -cnotmatch '\A[A-Za-z0-9.+-]+\z' -or ![IO.File]::Exists([IO.Path]::Combine($Texts, "$License.txt"))) {
                $Problems.Add("adapted code $($Name): no standard text for $License")
            }
            [void]$Standard.Add($License)
            $Attribution = $Source -creplace '^https://', ''
            foreach ($File in $Files) {
                try {
                    $Path = Resolve-VayunNoticeChild $Root $File
                } catch {
                    $Problems.Add("adapted code $($Name): $File does not exist or is not a plain path")
                    continue
                }
                if (!$Attribution -or !(Read-VayunNoticeText $Path).Contains($Attribution)) {
                    $Problems.Add("adapted code $($Name): $File does not name $Source")
                }
            }
            $Lines.AddRange([string[]]@(
                $Rule, "$Name ($License)", '', "Source: $Source", "Copyright: $($Entry['copyright'])",
                "Adapted: $($Entry['what'])", "In: $($Files -join ', ')",
                "Licence text: $License, under Standard licence texts at the end of this file.", ''
            ))
        }
    }
    if ($Problems.Count) { throw ("These packages need a licence decision:`n" + ($Problems -join "`n")) }
    if ($LibraryText) {
        $Lines.Add($LibraryText)
        $Lines.Add('')
    }
    if ($Standard.Count) {
        $Lines.AddRange([string[]]@($Bar, 'Standard licence texts', $Bar, ''))
        foreach ($Id in $Standard) {
            $Text = Read-VayunNoticeText ([IO.Path]::Combine($Texts, "$Id.txt"))
            $Lines.AddRange([string[]]@($Rule, $Id, '', $Text.Trim(), ''))
        }
    }
    return ($Lines -join "`n").Replace("`n", [Environment]::NewLine)
}

function Write-VayunNativeNotices {
    [CmdletBinding()]
    param(
        [Parameter(Mandatory)][string]$Root,
        [Parameter(Mandatory)][string]$OutFile,
        [hashtable]$RuntimeAssets
    )
    $ErrorActionPreference = 'Stop'
    if (![IO.Path]::IsPathRooted($Root) -or ![IO.Path]::IsPathRooted($OutFile) -or
        $Root -match '^[/\\]{2}' -or $OutFile -match '^[/\\]{2}' -or
        [IO.Path]::GetFileName($OutFile) -cne 'THIRD_PARTY_LICENSES.txt') {
        throw 'Expected absolute local paths and a THIRD_PARTY_LICENSES.txt output.'
    }
    $Root = [IO.Path]::GetFullPath($Root)
    $OutFile = [IO.Path]::GetFullPath($OutFile)
    if ([IO.File]::Exists($OutFile) -or [IO.Directory]::Exists($OutFile)) {
        throw 'Choose a fresh notices output.'
    }
    $Overrides = ConvertFrom-VayunNoticeJson (Read-VayunNoticeText (Resolve-VayunNoticeChild $Root 'scripts/license-overrides.json'))
    $Adapted = ConvertFrom-VayunNoticeJson (Read-VayunNoticeText (Resolve-VayunNoticeChild $Root 'scripts/adapted-code.json'))
    if ($Overrides['cargo'] -isnot [Collections.IDictionary] -or $Overrides['npm'] -isnot [Collections.IDictionary] -or
        $Adapted -isnot [array]) { throw 'Invalid licence overrides or adapted-code manifest.' }
    $ForRuntime = $PSBoundParameters.ContainsKey('RuntimeAssets')
    $Crates = @(Get-VayunRustNoticePackages $Root $Overrides['cargo'] -NativeRuntime:$ForRuntime)
    $Npm = @(Get-VayunNodeNoticePackages $Root $Overrides['npm'])
    $LibraryText = ''
    if ($ForRuntime) {
        . (Join-Path $PSScriptRoot 'windows-native-library-notices.ps1')
        $LibraryText = Get-VayunNativeLibraryNotices $Root $RuntimeAssets $Adapted
    }
    $Text = New-VayunNativeNoticeText $Root $Crates $Npm $Adapted $LibraryText
    [void][IO.Directory]::CreateDirectory([IO.Path]::GetDirectoryName($OutFile))
    # Do not replace or delete a file created by another writer during validation.
    $Stream = [IO.File]::Open($OutFile, [IO.FileMode]::CreateNew, [IO.FileAccess]::Write, [IO.FileShare]::None)
    try {
        try {
            $Bytes = [Text.UTF8Encoding]::new($false, $true).GetBytes($Text)
            $Stream.Write($Bytes, 0, $Bytes.Length)
        } finally {
            $Stream.Dispose()
        }
    } catch {
        [IO.File]::Delete($OutFile)
        throw
    }
    Write-Host "Wrote $($OutFile): $($Crates.Length) Rust, $($Npm.Length) npm"
}
