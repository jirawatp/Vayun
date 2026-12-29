# Builds the original build of a phase for qa/windows-runtime/phase-bench.md, in a worktree beside this one.
# Usage, under the Windows guard with --compile: scripts\build-phase-reference.ps1 -Phase 1|2
# It runs the build script of that commit as it is and installs nothing. Phase 1 downloads what its own
# script needs: computer-use, Python 3.12 and packages.
param([Parameter(Mandatory)][ValidateSet(1, 2)][int]$Phase)
$ErrorActionPreference = 'Stop'
$Commit = @{ 1 = '70aabdfafb1513f54b5112568661c4c000f26b0c'; 2 = '1914c1e5168b2acd054f0b2a4dd48a9870348100' }[$Phase]
$Source = [IO.Path]::GetFullPath("$PSScriptRoot\..\..\vayun-$($Commit.Substring(0, 8))")
if (!(Test-Path -LiteralPath $Source -PathType Container)) { throw "Add the worktree first: git worktree add --detach $Source $Commit" }
Set-Location -LiteralPath $Source
if ((git rev-parse HEAD) -ne $Commit -or (git status --porcelain --untracked-files=no)) { throw 'The worktree is not the unchanged original commit.' }
if (!(Test-Path node_modules)) { npm ci; if ($LASTEXITCODE) { throw 'npm ci failed.' } }
if ($Phase -eq 1) { & "$Source\scripts\build-exe.ps1" }
else { & "$Source\scripts\build-windows-app.ps1" -NativeRuntime -Name native-runtime-21 -DepsName native-deps-01 -BuildInputs }
if ($LASTEXITCODE) { exit $LASTEXITCODE }
