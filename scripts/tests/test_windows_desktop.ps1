# The runner of the desktop tests, with a script that stands in for the test program. Nothing is built, no window is
# opened and no input is sent.
$ErrorActionPreference = 'Stop'
$Script = Join-Path (Split-Path -Parent $PSScriptRoot) 'test-windows-desktop.ps1'
$Shell = [Environment]::ProcessPath
$Fixture = Join-Path ([IO.Path]::GetTempPath()) "vayun desktop $([guid]::NewGuid().ToString('N'))"
$null = New-Item -ItemType Directory $Fixture
$Fake = Join-Path $Fixture 'fake.ps1'
$Summary = Join-Path $Fixture 'summary.md'
$Source = [IO.File]::ReadAllText($Script)
$Lists = foreach ($Name in 'Modules', 'Pictures', 'MaySkip') {
    if ($Source -cnotmatch "(?s)\`$$Name = @\((.*?)\n\)") { throw "No list $Name." }
    , @([regex]::Matches($Matches[1], "'([^']+)'") | ForEach-Object { $_.Groups[1].Value })
}
$Modules, $Pictures, $MaySkip = $Lists
if (!$Modules -or $Pictures.Count -ne 2 -or $MaySkip.Count -ne 2) { throw 'The lists of the script could not be read.' }

# Behaves like libtest. What it does with a test comes from the plan.
[IO.File]::WriteAllText($Fake, @'
$Plan = [IO.File]::ReadAllText((Join-Path $PSScriptRoot 'plan.json')) | ConvertFrom-Json -AsHashtable
if ($args -ccontains '--list') {
    $Names = if ($args -ccontains '--ignored') { $Plan.ignored } else { @($Plan.tests) + @($Plan.ignored) }
    foreach ($Name in $Names) { "${Name}: test" }
    "`n$(@($Names).Count) tests, 0 benchmarks"
    exit 0
}
if ($args.Count -ne 5 -or $args[0] -cne '--exact' -or ($args[2..4] -join ' ') -cne '--include-ignored --nocapture --test-threads=1') { exit 9 }
$Name = $args[1]
Add-Content (Join-Path $PSScriptRoot 'ran.txt') $Name
$How = if ($Plan.how.ContainsKey($Name)) { $Plan.how[$Name] } else { 'ok' }
switch -CaseSensitive ($How) {
    'fails' { "test $Name ... FAILED"; 'the reason'; exit 101 }
    'hangs' {
        # A child as a test has one. It must not outlive the test either.
        $Child = [Diagnostics.Process]::Start([Environment]::ProcessPath, '-NoProfile -Command "Start-Sleep 60"')
        [IO.File]::WriteAllText((Join-Path $PSScriptRoot 'child.txt'), $Child.Id)
        Start-Sleep 60
    }
    'missing' { 'test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 9 filtered out'; exit 0 }
    'skips' { "test $Name ... SKIPPED: nothing here to try."; 'ok' }
    default { "test $Name ... ok" }
}
"`ntest result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 9 filtered out"
'@)

$Runner = [ordered]@{ GITHUB_ACTIONS = 'true'; RUNNER_ENVIRONMENT = 'github-hosted'; RUNNER_OS = 'Windows'
    VAYUN_TESTS_USE_THIS_DESKTOP = 'hosted-runner' }
$Tests = @($Modules | ForEach-Object { "${_}one"; "${_}two" }) + $MaySkip
function Invoke-Case([hashtable]$How = @{}, [hashtable]$Change = @{}, [string[]]$Listed = $Tests, [string[]]$Hidden = $Pictures, [int]$Seconds = 30) {
    Remove-Item (Join-Path $Fixture 'ran.txt'), $Summary -ErrorAction Ignore
    @{ tests = $Listed; ignored = @($Hidden) + 'other::needs_a_microphone'; how = $How } | ConvertTo-Json -Depth 5 |
        Set-Content (Join-Path $Fixture 'plan.json')
    $Start = [Diagnostics.ProcessStartInfo]::new($Shell)
    $Quote = { param($Text) "'" + $Text.Replace("'", "''") + "'" }
    $Command = "& $(& $Quote $Script) -Program $(& $Quote $Shell) -First '-NoProfile', '-File', $(& $Quote $Fake) -Seconds $Seconds; exit `$LASTEXITCODE"
    foreach ($Argument in '-NoProfile', '-NonInteractive', '-Command', $Command) { $Start.ArgumentList.Add($Argument) }
    $Start.RedirectStandardOutput = $true
    $Start.RedirectStandardError = $true
    $Start.Environment['GITHUB_STEP_SUMMARY'] = $Summary
    foreach ($Name in $Runner.Keys) {
        $Value = if ($Change.ContainsKey($Name)) { $Change[$Name] } else { $Runner[$Name] }
        if ($null -eq $Value) { $null = $Start.Environment.Remove($Name) } else { $Start.Environment[$Name] = $Value }
    }
    $Process = [Diagnostics.Process]::Start($Start)
    $Errors = $Process.StandardError.ReadToEndAsync()
    $Text = $Process.StandardOutput.ReadToEnd() + $Errors.Result
    $Process.WaitForExit()
    $Ran = Join-Path $Fixture 'ran.txt'
    @{ Code = $Process.ExitCode; Text = $Text; Ran = @(if (Test-Path $Ran) { Get-Content $Ran }) }
}
function Assert-Case([hashtable]$Case, [int]$Code, [string[]]$Says, [int]$Ran) {
    $Missing = @($Says | Where-Object { !$Case.Text.Contains($_) })
    if ($Case.Code -ne $Code -or $Missing -or $Case.Ran.Count -ne $Ran) {
        throw "Expected exit $Code, $Ran tests and '$Missing'. Got exit $($Case.Code), $($Case.Ran.Count) tests:`n$($Case.Text)"
    }
}

try {
    $All = $Tests.Count + $Pictures.Count
    $Case = Invoke-Case
    Assert-Case $Case 0 "$All tests: $All ok, 0 failed, 0 skipped" $All
    if (Compare-Object $Case.Ran (@($Tests) + $Pictures)) { throw "Other tests ran: $($Case.Ran)" }
    if (![IO.File]::ReadAllText($Summary).Contains("| ``$($Pictures[0])`` | ok |")) { throw 'No table in the summary.' }

    # Anywhere but on a hosted runner that was told to: not even the list is read.
    foreach ($Change in @{ VAYUN_TESTS_USE_THIS_DESKTOP = $null }, @{ VAYUN_TESTS_USE_THIS_DESKTOP = '1' }, @{ GITHUB_ACTIONS = $null },
        @{ RUNNER_ENVIRONMENT = 'self-hosted' }, @{ RUNNER_ENVIRONMENT = $null }, @{ RUNNER_OS = 'Linux' }) {
        Assert-Case (Invoke-Case -Change $Change) 1 'They only run in windows-desktop.yml' 0
    }

    # One failure does not stop the others, and each kind is named.
    $How = @{ $Tests[0] = 'fails'; $Tests[1] = 'missing'; $Tests[2] = 'skips'; $Tests[-1] = 'skips' }
    Assert-Case (Invoke-Case $How) 1 @("$All tests: $($All - 4) ok, 3 failed, 1 skipped", 'the reason', 'FAILED: it did not run',
        'FAILED: it skipped itself: nothing here to try.', "::warning::Not checked: $($Tests[-1]), skipped: nothing here to try.") $All
    # Only the ones that may.
    Assert-Case (Invoke-Case @{ $Tests[-1] = 'skips'; $Tests[-2] = 'skips' }) 0 "$($All - 2) ok, 0 failed, 2 skipped" $All

    # A test that hangs is ended with what it started.
    Assert-Case (Invoke-Case @{ $Tests[0] = 'hangs' } -Seconds 5) 1 'FAILED: not over after 5 s' $All
    $Child = [int](Get-Content (Join-Path $Fixture 'child.txt'))
    if (Get-Process -Id $Child -ErrorAction Ignore | Where-Object { !$_.HasExited }) { throw 'A child outlived its test.' }

    # A renamed module or picture test does not pass unnoticed.
    Assert-Case (Invoke-Case -Listed ($Tests | Where-Object { !$_.StartsWith($Modules[-1]) })) 1 "No test in $($Modules[-1])" 0
    Assert-Case (Invoke-Case -Hidden $Pictures[0]) 1 "No ignored test $($Pictures[1])" 0

    # Every name is one of the real tests, in the module that the name says: a file, or `mod x { }` inside one.
    $Rust = Join-Path (Split-Path -Parent (Split-Path -Parent $PSScriptRoot)) 'src-tauri/src'
    foreach ($Name in $Modules + $Pictures + $MaySkip) {
        $Rest = $Name.TrimEnd(':') -split '::'
        $File = $Rust
        $Text = ''
        while ($Rest) {
            $Next = "$File/$($Rest[0])"
            $Found = @("$Next.rs", "$Next/mod.rs" | Where-Object { Test-Path $_ -PathType Leaf })
            if (!$Found -and !(Test-Path $Next -PathType Container)) { break }
            $File = $Next
            $Text = if ($Found) { [IO.File]::ReadAllText($Found[0]) }
            $Rest = @($Rest | Select-Object -Skip 1)
        }
        $Test = if ($Name.EndsWith('::')) { @() } else { "fn $($Rest[-1])\("; $Rest = @($Rest | Select-Object -SkipLast 1) }
        $Inside = @($Rest | ForEach-Object { "mod $_ \{" }) + '#\[test\]' + $Test
        # Nothing between them may open another module.
        if ("$Text" -cnotmatch "(?s)$($Inside -join '(?:(?!\bmod \w+ \{).)*?')") { throw "No test $Name in $File." }
    }
    Write-Output 'Desktop test runner: ok'
} finally { Remove-Item -Recurse -Force $Fixture }
