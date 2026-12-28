# Build the Windows helper under build\windows-driver beside the portable CPython runtime and the
# bridge's dependencies installed into it. build-exe.ps1 puts it into the installer, so the installed
# app runs the agent without a checkout.
# Usage: scripts\bundle-runtime.ps1
$ErrorActionPreference = "Stop"
$Root = Split-Path -Parent $PSScriptRoot
. "$PSScriptRoot\windows-rustflags.ps1"
# The computer-use commit Vayun is tested with, and its repository: scripts\computer-use.ref.
function CuValue([string]$key) {
  ((Get-Content (Join-Path $PSScriptRoot "computer-use.ref")) | Where-Object { $_ -match "^$key=" }) -replace "^$key=", ""
}
$CuRepo = CuValue "repo"
$CuRef = CuValue "ref"
$Build = Join-Path $Root "build"
$CuDir = Join-Path $Build "computer-use"
$Runtime = Join-Path $Build "runtime"
$Wheels = Join-Path $Build "wheels"

function Run([string]$what) {
  if ($LASTEXITCODE) { throw "$what failed with exit code $LASTEXITCODE." }
}

if (-not (Get-Command uv -ErrorAction SilentlyContinue)) { throw "uv is needed: https://docs.astral.sh/uv/" }
if (-not (Get-Command cargo -ErrorAction SilentlyContinue)) { throw "Rust is needed: https://rustup.rs" }

$head = if (Test-Path "$CuDir\.git") { git -C $CuDir rev-parse HEAD } else { "" }
if ($head -ne $CuRef) {
  if (Test-Path $CuDir) { Remove-Item -Recurse -Force $CuDir }
  git init -q $CuDir; Run "git init"
  git -C $CuDir fetch -q --depth 1 $CuRepo $CuRef; Run "Fetching computer-use"
  git -C $CuDir checkout -q FETCH_HEAD; Run "Checking out computer-use"
}
# Applies scripts\computer-use-patches; a patch that does not apply stops the build.
uv run -q --no-project --python 3.12 python "$PSScriptRoot\computer_use_patches.py" apply $CuDir
Run "Patching computer-use"

Write-Host "Building the computer-use wheel (its C# helper and Rust reader)."
$FlagsBefore = $env:CARGO_ENCODED_RUSTFLAGS
if (Test-Path $Wheels) { Remove-Item -Recurse -Force $Wheels }
Push-Location $CuDir
try {
  uv venv -q --clear --python 3.12 .build\venv; Run "Creating the build environment"
  uv pip install -q --python .build\venv --group build -r pyproject.toml; Run "Installing build tools"
  $env:CARGO_ENCODED_RUSTFLAGS = Get-VayunWindowsRustFlags
  uv run -q --no-project --python .build\venv python -m build --wheel --no-isolation --outdir $Wheels
  Run "Building the computer-use wheel"
} finally {
  $env:CARGO_ENCODED_RUSTFLAGS = $FlagsBefore
  Pop-Location
}
$wheel = (Get-ChildItem "$Wheels\*.whl" | Select-Object -First 1).FullName
if (-not $wheel) { throw "The computer-use build produced no wheel in $Wheels." }

Write-Host "Installing it into a portable Python."
uv python install -q 3.12; Run "Installing Python 3.12"
$python = uv python find --managed-python 3.12; Run "Finding Python 3.12"
if (Test-Path $Runtime) { Remove-Item -Recurse -Force $Runtime }
Copy-Item -Recurse (Split-Path -Parent $python) $Runtime
# Cloud voice (live: websockets) and its local speech models (local-words: sherpa-onnx, numpy) come too, as on Apple
# silicon: the Qwen brain and every Cloud voice provider connect with websockets.
# Detaching the voice DLLs must not leave links to the shared wheel cache.
uv pip install -q --python "$Runtime\python.exe" --link-mode copy --break-system-packages `
  -r "$Root\bridge\pyproject.toml" --extra live --extra local-words "$wheel[agent]" `
  opentelemetry-exporter-otlp-proto-common "sherpa-onnx==2.0.4" "sherpa-onnx-core==2.0.4"
Run "Installing computer-use into the runtime"
$Reader = "$Runtime\Lib\site-packages\computer_use\interaction\read\accessibility\_ax_read.pyd"
& "$Runtime\python.exe" -I -B "$PSScriptRoot\check_windows_paths.py" $Reader
Run "Checking the Windows accessibility reader for local paths"
# Windows never bundles the local model's MLX backend, so the packages only it needs go too, except those the extras
# above bundle (left-out-unless-mlx.txt also serves the Linux and Intel Mac runtimes, which have no Cloud voice).
$Bundled = @("websockets")
$unlessMlx = Join-Path $Build "left-out-unless-mlx.txt"
Get-Content "$PSScriptRoot\left-out-unless-mlx.txt" |
  Where-Object { $Bundled -notcontains ($_ -replace "#.*", "").Trim().ToLower() } |
  Set-Content -Encoding ascii $unlessMlx
$leftOut = "$PSScriptRoot\left-out-packages.txt", $unlessMlx, "$PSScriptRoot\left-out-windows.txt"
# Windows voice uses the conversion tables compiled into vayun_speech.dll.
# Keep the reference wheel in the checkout and other platforms only.
uv pip uninstall --python "$Runtime\python.exe" --break-system-packages -r $leftOut[0] -r $leftOut[1] -r $leftOut[2] opencc
Run "Leaving out the packages the app never imports"
# Deletes what nothing the app runs reads: test suites, pip, headers, Tcl/Tk and more (see the script).
& "$Runtime\python.exe" -B -s "$Root\scripts\prune_runtime.py" $Runtime; Run "Pruning the runtime"
& "$Runtime\python.exe" -I -B "$PSScriptRoot\prepare_windows_driver.py" prepare
Run "Separating the Windows driver from the private Python runtime"
# Hash-checked bytecode stays valid after copies reset file times, so Python never rewrites it in the app.
# One process: with -j 0 the worker processes start by importing standard modules (pickle, _compat_pickle, ...)
# from this same Lib while compileall replaces their .pyc files, and Windows refuses to replace a file another
# process has open (PermissionError: [WinError 5]), so builds failed at random.
& "$Runtime\python.exe" -m compileall -q -f -j 1 -s $Runtime --invalidation-mode unchecked-hash "$Runtime\Lib"
Run "Compiling the runtime's bytecode"

$userPath = $env:PYTHONPATH
$env:PYTHONPATH = "$Root\bridge"
try {
  & "$Runtime\python.exe" -B -s "$PSScriptRoot\check_left_out.py" @leftOut "$Runtime\Lib\site-packages"
  Run "Checking the packages left out"
  & "$Runtime\python.exe" -B -s "$Root\scripts\check_runtime.py"; Run "Checking the runtime"
}
finally { $env:PYTHONPATH = $userPath }
Write-Host "Runtime: $Runtime"
