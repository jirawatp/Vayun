# Run the Windows driver's end-to-end tests on the real desktop of a hosted runner: real windows, the real mouse and
# keyboard, and pictures from the compositor. They take over the desktop, so this refuses to run anywhere else, and the
# tests check that again themselves (src-tauri/src/desktop_driver/testbed.rs).
# Every test gets a process of its own and a time limit. Only that process and those it started are ever ended.
# Used by .github/workflows/windows-desktop.yml.
#Requires -Version 7
param(
    [string]$Program = '',   # a test program that is already built
    [string[]]$First = @(),  # arguments before all others; only the test of this script needs them
    [ValidateRange(1, 600)][int]$Seconds = 240
)
Set-StrictMode -Version 3
$ErrorActionPreference = 'Stop'

# Every test of these modules. A module without a test fails the run, so that a new name cannot go unnoticed.
$Modules = @(
    'desktop_driver::testbed::'
    'desktop_driver::hosted::'
    'desktop_driver::input::wine::'
    'desktop_driver::directed::win32::tests::'
    'desktop_driver::stream::win32::tests::'
    'desktop_driver::elements::uia::tests::'
    'desktop_driver::process::tests::'
    'native_agent::desktop::driver::background::tests::'
    'native_agent::desktop::driver::background::with_a_driver_process::'
    'native_agent::desktop::driver::joined::'
    'native_agent::desktop::locator::area::tests::'
)
# Ignored everywhere else, because they need a real compositor. Other ignored tests need more than this and stay out.
$Pictures = @(
    'desktop_driver::stream::win32::tests::the_real_display_gives_pictures_of_the_right_size'
    'native_agent::desktop::driver::background::with_a_driver_process::a_real_window_gives_the_same_picture_twice_and_none_when_it_is_protected'
)
# These depend on the programs that the runner's Windows has. Any other test that skips itself here is a failure.
$MaySkip = @(
    'native_agent::desktop::driver::joined::lists::a_checkbox_of_a_covered_program_is_switched_by_its_number'
    'desktop_driver::hosted::a_program_of_windows_lists_its_controls'
)

$Hosted = $env:GITHUB_ACTIONS -ceq 'true' -and $env:RUNNER_ENVIRONMENT -ceq 'github-hosted' -and $env:RUNNER_OS -ceq 'Windows'
if (!$Hosted -or $env:VAYUN_TESTS_USE_THIS_DESKTOP -cne 'hosted-runner') {
    throw 'These tests take over the mouse, the keyboard and the screen. They only run in windows-desktop.yml on a hosted runner.'
}

function Invoke-VayunTests([string[]]$Arguments, [int]$Limit) {
    $Start = [Diagnostics.ProcessStartInfo]::new($Program)
    foreach ($Argument in $First + $Arguments) { $Start.ArgumentList.Add($Argument) }
    $Start.UseShellExecute = $false
    $Start.RedirectStandardInput = $true
    $Start.RedirectStandardOutput = $true
    $Start.RedirectStandardError = $true
    $Process = [Diagnostics.Process]::Start($Start)
    try {
        $Process.StandardInput.Close()
        $Reads = @($Process.StandardOutput.ReadToEndAsync(), $Process.StandardError.ReadToEndAsync())
        $Ended = $Process.WaitForExit($Limit * 1000)
        if (!$Ended) {
            $Process.Kill($true)
            $null = $Process.WaitForExit(10000)
        }
        # A program that was started by the test and still runs would keep the pipes open.
        $null = [Threading.Tasks.Task]::WaitAll([Threading.Tasks.Task[]]$Reads, 10000)
        $Said = foreach ($Read in $Reads) { if ($Read.IsCompletedSuccessfully) { $Read.Result } }
        [pscustomobject]@{ Ended = $Ended; Code = if ($Ended) { $Process.ExitCode } else { $null }; Text = $Said -join "`n" }
    } finally { $Process.Dispose() }
}
function Get-VayunTestNames([string[]]$Arguments) {
    $List = Invoke-VayunTests $Arguments 60
    if (!$List.Ended -or $List.Code -ne 0) { throw "The test program did not list its tests.`n$($List.Text)" }
    foreach ($Line in $List.Text -split '\r?\n') { if ($Line -cmatch '^(\S+): test$') { $Matches[1] } }
}

if (!$Program) {
    $Root = Split-Path -Parent $PSScriptRoot
    # generate_context! needs the folder, the tests never load it.
    $null = New-Item -ItemType Directory -Force (Join-Path $Root 'dist')
    $Messages = cargo test --locked --manifest-path (Join-Path $Root 'src-tauri/Cargo.toml') --lib --no-run `
        --message-format=json-render-diagnostics
    if ($LASTEXITCODE) { throw 'The tests did not build.' }
    $Built = foreach ($Line in $Messages) {
        $Message = $Line | ConvertFrom-Json -AsHashtable
        if ($Message['reason'] -ceq 'compiler-artifact' -and $Message['profile']['test'] -and $Message['executable']) {
            $Message['executable']
        }
    }
    if (@($Built).Count -ne 1) { throw "Expected one test program, found $(@($Built).Count)." }
    $Program = @($Built)[0]
}

$Known = @(Get-VayunTestNames '--list')
$Ignored = @(Get-VayunTestNames '--list', '--ignored')
$Names = foreach ($Module in $Modules) {
    $Found = @($Known | Where-Object { $_.StartsWith($Module, [StringComparison]::Ordinal) -and $_ -cnotin $Ignored })
    if (!$Found) { throw "No test in ${Module}: was it renamed? Change `$Modules in $($MyInvocation.MyCommand.Name)." }
    $Found
}
foreach ($Name in $Pictures) { if ($Name -cnotin $Ignored) { throw "No ignored test ${Name}: was it renamed?" } }

Write-Output "$([Runtime.InteropServices.RuntimeInformation]::OSDescription), $(@($Names).Count + $Pictures.Count) tests"
$Rows = foreach ($Name in @($Names) + $Pictures) {
    $Clock = [Diagnostics.Stopwatch]::StartNew()
    $Run = Invoke-VayunTests @('--exact', $Name, '--include-ignored', '--nocapture', '--test-threads=1') $Seconds
    $Skip = [regex]::Match($Run.Text, '(?m)SKIPPED: ([^\r\n]+)')
    $Result = if (!$Run.Ended) { "FAILED: not over after $Seconds s" }
    elseif ($Run.Code -ne 0) { 'FAILED' }
    elseif ($Run.Text -cnotmatch '(?m)^test result: ok\. 1 passed;') { 'FAILED: it did not run' }
    elseif (!$Skip.Success) { 'ok' }
    elseif ($Name -cin $MaySkip) { "skipped: $($Skip.Groups[1].Value)" }
    else { "FAILED: it skipped itself: $($Skip.Groups[1].Value)" }
    Write-Host ('{0,6:n1} s  {1}  {2}' -f $Clock.Elapsed.TotalSeconds, $Name, $Result)
    if ($Result.StartsWith('FAILED')) { Write-Host "::group::$Name`n$($Run.Text)`n::endgroup::" }
    [pscustomobject]@{ Name = $Name; Result = $Result; Time = $Clock.Elapsed.TotalSeconds }
}

$Failed = @($Rows | Where-Object { $_.Result.StartsWith('FAILED') })
$Skipped = @($Rows | Where-Object { $_.Result.StartsWith('skipped') })
$Total = "$($Rows.Count) tests: $($Rows.Count - $Failed.Count - $Skipped.Count) ok, $($Failed.Count) failed, $($Skipped.Count) skipped"
foreach ($Row in $Skipped) { Write-Output "::warning::Not checked: $($Row.Name), $($Row.Result)" }
Write-Output $Total
if ($env:GITHUB_STEP_SUMMARY) {
    $Lines = @("### Driver on a real desktop: $Total", '', '| Test | Result | Seconds |', '| --- | --- | --- |')
    $Lines += foreach ($Row in $Rows) { "| ``$($Row.Name)`` | $($Row.Result) | $($Row.Time.ToString('n1')) |" }
    Add-Content -LiteralPath $env:GITHUB_STEP_SUMMARY -Value $Lines -Encoding utf8
}
if ($Failed) { exit 1 }
