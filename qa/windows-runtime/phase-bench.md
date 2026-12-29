# Run a phase comparison on a Windows 11 PC

[qa/phase_bench.py](../phase_bench.py) runs the same synthetic work on the original build and the end build of a phase
and gives a verdict for every metric. This page has the steps. The rule and how to read the result are in
[docs/performance.md](../../docs/performance.md#compare-two-builds-on-a-pc). No results are recorded here yet: the kit
was written and tested without a Windows PC.

It takes a few evenings. The PC has to be left alone while it measures: about 3.8 hours for the seven workloads
of Phase 1 and 4.2 hours for the eight of Phase 2.

## What it does to the PC

- It starts `vayun.exe` and its workers from the two folders you name, in Demo, against a scripted app or, in `window`,
  as the whole app in dry mode. Every run has a new settings folder under `build\`. The bar of Vayun appears on the
  screen. Nothing is clicked or typed, and dry mode sends no input in any build.
- In `window` the kit opens [a small window of its own](../bench-window/main.rs) with ten names and a strip of squares.
  That is the only window it asks a build to look at. The two newer builds refuse every other one. The pictures stay in
  memory. The window reads no input and opens no file or connection.
- It needs no key, no model and no network. It says yes to two questions only: the two pretend steps of the scripted
  Agent in `worker`, which has no way to reach the computer, and looking at the kit's own window. It declines every other
  question or stops the task.
- In `question` the browser of the Demo opens its DevTools port, on this computer only and only while the Demo runs. The
  kit asks the bar's page over it when a question is on the screen.
- Everything together, the kit included, stays under the
  [limits for Windows tests](../../native/guard/README.md): 10% CPU, 1,920 MiB, 32 processes, below normal priority.
  Only with `--without-cpu-cap` the 10% does not apply. The other three always do.
- It looks at the free memory every five seconds, and stops when the PC runs short of it.
- It never installs, updates or removes anything. It refuses a folder with an uninstaller, and it does not start while
  a Vayun is open, also one that an MCP client started. It ends only processes it started.
- The desktop app makes its folder `%LOCALAPPDATA%\com.jirawatp.vayun` if it is missing. Settings and the browser profile
  go to the folder of the run instead. Step 3 checks that.
- It writes two JSON files into the folder after `--out`. They hold numbers, digests, the Windows build number, the
  number of processors and the memory size. A path, a user name or a computer name stops the report from being saved.

## 1. Prepare

Use PowerShell 7 in the checkout that has the kit, and the same window for all steps. `Phase` is 1 or 2.

```powershell
$Kit = (Get-Location).Path
$Phase = 1
$Work = "$Kit\build\phase-$Phase"
New-Item -ItemType Directory -Force $Work | Out-Null
uv venv --python 3.12 "$Work\python"
uv pip install --python "$Work\python" "mcp>=1.2,<2" "pillow>=13,<14"
$Py = "$Work\python\Scripts\python.exe"
& $Py -I -B qa\phase_bench.py plan
```

The two packages are for the scripted app that the kit takes from the tests, and for reading its own window out of a
picture. Neither build under test uses them.

Build the test window once. It needs one library, which `cargo` downloads if this PC does not have it yet:

```powershell
cargo build --release --locked --manifest-path qa/bench-window/Cargo.toml --target-dir build/bench-window
```

## 2. Get the two builds, without installing them

Both are plain folders. Do not run a setup `.exe`, and do not add `-Install` to any command. Building needs Rust,
Node.js, uv and the Visual Studio C++ Build Tools. It downloads and compiles, so do it before the measuring and not
between two runs.

### The original build of Phase 1

`70aabdfa` in a worktree of its own. Its own script builds the application folder in `src-tauri\target\release` before
it makes a setup file from it. Copy what the setup file would hold.

```powershell
$Source = "$Kit\..\vayun-70aabdfa"
git fetch origin 70aabdfafb1513f54b5112568661c4c000f26b0c
git worktree add --detach $Source 70aabdfafb1513f54b5112568661c4c000f26b0c
Push-Location $Source
npm ci
scripts\build-exe.ps1
Pop-Location

$Release = "$Source\src-tauri\target\release"
New-Item -ItemType Directory "$Work\reference" | Out-Null
Copy-Item "$Release\vayun.exe", "$Release\LICENSE", "$Release\NOTICE", "$Release\THIRD_PARTY_LICENSES.txt" "$Work\reference"
Copy-Item -Recurse "$Release\bridge" "$Work\reference\bridge"
```

`reference\bridge` must hold `openskydive_bridge`, `runtime` and `screen-stream-win`, and nothing else. Use a new
worktree: an older `target` folder can still hold files of another version.

### The end build of Phase 1

The [native package](../../docs/rust-migration.md#isolated-native-windows-development-package) is a folder already.
Build it at the commit that ends the phase, with an unused number. It compiles offline, so the first two lines fetch
what it needs. A checkout that was used before can still have a `build\native-deps-01` with a `windows-driver` folder.
That is the set of the [original build of Phase 2](#phase-2), and this build refuses it: keep it, and give the new set
another number.

```powershell
npm ci
cargo fetch --locked --manifest-path src-tauri/Cargo.toml
scripts\provision-windows-native-deps.ps1 -Name native-deps-01    # Not when build\native-deps-01 holds this set already
scripts\build-windows-app.ps1 -NativeRuntime -Name native-runtime-22 -DepsName native-deps-01 -BuildInputs
$End = "$Kit\build\native-runtime-22"
$Reference = "$Work\reference"
```

Run it in your own window. The compiler alone takes more memory than the [job runner](../../native/guard/README.md)
allows.

### Phase 2

Both sides are native packages. The original is the commit immediately before the first C# removal, and it stays the
same through every fix: `1914c1e5168b2acd054f0b2a4dd48a9870348100`. It has every Phase 1 route in Rust, no Python in its
native package, and the C# driver.

Its `native-deps-01` has eight pinned files: six of the C# driver and the two speech libraries. The set for the end build
has only the libraries and is not enough, and a driver that is built again has other digests and is refused. So copy the
folder from the checkout that built the earlier packages. If it is gone, copy an earlier package that has those files,
such as `build\native-runtime-07`, to `$Source\build`, and take the set out of it in `$Source` with
`scripts\stage-windows-native-deps.ps1 -SourceName native-runtime-07 -Name native-deps-01`.

```powershell
$OldDeps = "C:\path\to\the\earlier\checkout\build\native-deps-01"
$Source = "$Kit\..\vayun-1914c1e5"
git fetch origin 1914c1e5168b2acd054f0b2a4dd48a9870348100
git worktree add --detach $Source 1914c1e5168b2acd054f0b2a4dd48a9870348100
New-Item -ItemType Directory "$Source\build" | Out-Null
Copy-Item -Recurse $OldDeps "$Source\build\native-deps-01"
Push-Location $Source
npm ci
"src-tauri", "native/speech" | ForEach-Object { cargo fetch --locked --manifest-path "$_/Cargo.toml" }
scripts\stage-windows-native-deps.ps1 -Name native-deps-01 -AuditOnly
scripts\build-windows-app.ps1 -NativeRuntime -Name native-runtime-20 -DepsName native-deps-01 -BuildInputs
Pop-Location
Copy-Item -Recurse "$Source\build\native-runtime-20" "$Work\reference"
```

The end build comes from the commit that ends the phase, with the commands above. The standard installer holds the same
files, but take the folder and not the setup file.

## 3. Try one block

Close Vayun from its tray menu, and everything else that works in the background. On a laptop, plug in the charger. Keep
the PC from sleeping. One block takes 3 to 12 minutes per workload and shows whether both builds run. It is too little for a verdict.

```powershell
function Get-VayunFiles {
  Get-ChildItem "$env:APPDATA\com.jirawatp.vayun", "$env:LOCALAPPDATA\com.jirawatp.vayun" -Recurse -Force -File -ErrorAction Ignore |
    ForEach-Object { "$($_.FullName) $($_.Length) $($_.LastWriteTimeUtc.Ticks)" }
}
$Before = @(Get-VayunFiles)
& $Py -I -B qa\phase_bench.py run --blocks 1 --only mcp-drive `
  --build "reference=$Reference" --build "end=$End" --out "$Work\trial"
& $Py -I -B qa\phase_bench.py run --blocks 1 --only desktop-demo --only window --only question `
  --build "reference=$Reference" --build "end=$End" --out "$Work\trial"
```

With `window`, wait for the small window before you leave. Windows may keep it behind the others. The kit then asks for
one click into it, and Windows lets it come to the front by itself from then on.

Every line should end in `ok`. A line with `FAILED` names the step and the kind of error. Solve that before a full run.

Then check that the trial left the files of an installed Vayun alone. The last command must print nothing.

```powershell
Compare-Object $Before @(Get-VayunFiles)
```

## 4. Measure

The first build is the original one. The workloads can run on different evenings: use the same two folders and the same
`--out`, and restart the PC before each. Do not change the checkout in between. Another version of the kit, another
Windows build or another build folder starts a new report.

```powershell
$Report = "$Work\report"
$Run = "qa\phase_bench.py", "run", "--build", "reference=$Reference", "--build", "end=$End", "--out", $Report
& $Py -I -B @Run --only mcp-handoff --only mcp-drive     # about 0.9 hours
& $Py -I -B @Run --only mcp-decision --only worker       # about 1 hour
& $Py -I -B @Run --only window --only question           # about 1 hour, with the click of step 3
& $Py -I -B @Run --only desktop-demo                     # about 1 hour
& $Py -I -B @Run --only driver-pipe                      # about 0.5 hours in Phase 2, a second in Phase 1
```

Ctrl+C stops the kit and what it started. The workloads that are done are kept. The open one is noted as interrupted,
with the runs that had failed by then, and has to be run again.

Two more sessions are worth an evening each. They can run on any day, each into a folder of its own:

```powershell
# How far apart does this PC measure one and the same program? Do this first: it tells whether the PC is quiet enough.
& $Py -I -B qa\phase_bench.py run --itself --build "reference=$Reference" --out "$Work\noise" --only mcp-drive --only worker
& $Py -I -B qa\phase_bench.py compare "$Work\noise\reference.json" "$Work\noise\reference-again.json"

# The times as in daily use, without the CPU cap. In a new window: the cap of an earlier run stays with its window.
$Free = "qa\phase_bench.py", "run", "--without-cpu-cap", "--build", "reference=$Reference", "--build", "end=$End", "--out", "$Work\free"
& $Py -I -B @Free --only mcp-drive --only desktop-demo
```

## 5. Compare

```powershell
& $Py -I -B qa\phase_bench.py compare "$Report\reference.json" "$Report\end.json" --json "$Work\verdict.json"
$LASTEXITCODE
```

| Exit code | Meaning |
| ---: | --- |
| 0 | Every measured metric passed. Not a permission to install: see the list the command prints. |
| 1 | At least one metric is worse than in the original build, or a run of the end build failed. |
| 2 | A metric shows no gain, evidence is missing, noisy or inconclusive, the two files cannot be compared, or the verdict could not be shown or saved. |

`summary` prints the same as Markdown for a reader: the points the owner asked for, then every metric with its value
before and after and whether it is better. With four files it adds the times without the CPU cap.

```powershell
& $Py -I -B qa\phase_bench.py summary "$Report\reference.json" "$Report\end.json" > "$Work\summary.md"
& $Py -I -B qa\phase_bench.py summary "$Report\reference.json" "$Report\end.json" "$Work\free\reference.json" "$Work\free\end.json"
```

Without `--all`, `compare` lists only what did not pass. `no gain` means the same value as before: improve it, or have the owner
decide that it cannot get better, and write that down. For `inconclusive`, measure again with more blocks (`--blocks 10`) into
a new folder. For `noisy`, first find out what else ran on the PC. Do not choose between two reports: keep both, and say
in the write-up why the second one was made. Put the two reports and the verdict under `qa/windows-runtime/` with the
commits of both builds.

## 6. Clean up

```powershell
git worktree remove --force "$Kit\..\vayun-70aabdfa"   # Phase 2: vayun-1914c1e5
Remove-Item -Recurse "$Work\trial"
Remove-Item -Recurse "$Kit\build\vayun-phase-*"   # Only there when Windows still had a file of a run in use.
```

Keep `$Work\reference` until the phase is accepted. Every fix is compared with that same folder.
