# Run a phase comparison on a Windows 11 PC

[qa/phase_bench.py](../phase_bench.py) runs the same synthetic work on the original build and the end build of a phase
and gives a verdict for every metric. This page has the steps. The rule and how to read the result are in
[docs/performance.md](../../docs/performance.md#compare-two-builds-on-a-pc). No results are recorded here yet: the kit
was written and tested without a Windows PC.

It takes a few evenings. The PC has to be left alone while it measures: about 3.9 hours for the seven workloads
of Phase 1 and 4.4 hours for the eight of Phase 2.

## What is measured

Every value has to be better in the end build, for every workload on its own. The names are those of `compare`. The three
network rows are about this PC only: the MCP process and the app talk over it, and neither may reach past it.

| Point | Metrics | Workload that gives it | What it leaves out |
| --- | --- | --- | --- |
| Start | `start_cold_ms` | every one but `question` | The first start after a restart. The kit starts each build once before it times anything, so Windows has the files in memory. |
| Warm start | `start_warm_ms` | `mcp-handoff`, `mcp-drive`, `mcp-decision`, `desktop-demo`, `worker`, `driver-pipe` | |
| First answer | `client_start_ms` | `desktop-demo`, `window` | The first answer of a model needs a key, so by hand. |
| Observation | `first_observe_ms`, `observe_new_ms`, `observe_ms`, `labels_missed` | `window`, `mcp-drive`, `desktop-demo`, `worker` | Only `window` looks at a real window. The others use invented ones and show the cost around it. |
| Frame age | `picture_age_ms`, `stale_frames`, `frame_age_ms` | `window`, `mcp-decision` | `mcp-decision` uses invented pictures. Streaming a window is not measured: it belongs to a task of a model. |
| Question to a person | `shown_ms`, `approval_ms` | `question`, `desktop-demo`, `worker` | A question in the panel. The page is the same, so `question` stands for it. |
| Stop | `stop_ms`, `cancel_ms`, `close_ms` | every one but `question` | Stopping a real click or keystroke: the kit never sends one. |
| Throughput | `work_per_s` | every one but `question` | |
| Other waits | `tools_list_ms`, `status_ms`, `begin_ms`, `handoff_ms`, `task_ms`, `act_ms`, `plan_ms`, `plan_external_ms`, `plan_vision_ms`, `finish_ms`, `reconnect_ms`, `transaction_ms` | every one but `question` | |
| CPU | `cpu_start_ms`, `cpu_idle_ms`, `cpu_active_ms`, `cpu_total_ms`, `cpu_active_percent` | every one but `question` | |
| Memory, steady | `private_idle`, `ws_idle`, `growth_private` | every one but `question` | |
| Memory, peak | `private_peak`, `ws_peak` | every one but `question` | |
| Memory after stop | `private_stopped`, `ws_stopped` | every one but `question` | |
| GPU | `gpu_idle_percent`, `gpu_active_percent`, `gpu_memory_idle`, `gpu_memory_peak`, `gpu_memory_stopped` | every one but `question` | Only `window` captures. A PC whose driver has no GPU counters reports `missing`. |
| Handles | `handles_idle`, `handles_peak`, `handles_stopped`, `growth_handles` | every one but `question` | |
| Threads | `threads_idle`, `threads_peak`, `threads_stopped`, `growth_threads` | every one but `question` | |
| Processes | `processes_idle`, `processes_peak`, `processes_stopped` | every one but `question` | |
| Disk space | `disk_bytes` | the two folders, exact to the byte | `compare --all` lists the bytes of each file. The size of the setup file is not in it. |
| Disk traffic | `io_read`, `io_write` | every one but `question` | Windows counts files, pipes and devices together for a process. |
| Network | `net_connections`, `net_requests`, `net_bytes` | `mcp-handoff`, `mcp-drive`, `mcp-decision`, `desktop-demo`, `window` | Requests to a model need a key, so by hand. |
| Must stay at zero | `failed_runs`, `leftover`, `net_remote` | every one | |
| Voice, silent and off | none | by hand, step 5 | A build with voice on opens the microphone. The kit never does that. |

The times also exist without the CPU cap, in a session of their own (step 4). An end build that is equal at a value that
cannot fall passes: one process, one connection for each end, no growth, no GPU use, no name missed and no stale picture.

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

Use PowerShell 7 in the checkout that has the kit, and one window for steps 1 to 3. `Phase` is 1 or 2.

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
the PC from sleeping. One block takes 4 to 14 minutes per workload and shows whether both builds run. It is too little for a verdict.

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

Every line should end in `ok`. The first two lines of a workload say "before the first block" and "times not used": each
build is started once, the end build first, because the first start loads what both share. A line with `FAILED` names the
step and the kind of error, and counts in every line. Solve that before a full run.

Then check that the trial left the files of an installed Vayun alone. The last command must print nothing.

```powershell
Compare-Object $Before @(Get-VayunFiles)
```

## 4. Measure

The first build is the original one. The workloads can run on different evenings: use the same two folders and the same
`--out`, and restart the PC before each. Do not change the checkout in between. Another version of the kit, another
Windows build or another build folder starts a new report.

A new window has forgotten the names of the steps before, and a restart closes the old one. Give them again in the
checkout, with your number of the phase and your folder of the end build:

```powershell
$Kit = (Get-Location).Path
$Phase = 1
$Work = "$Kit\build\phase-$Phase"
$Py = "$Work\python\Scripts\python.exe"
$Reference = "$Work\reference"
$End = "$Kit\build\native-runtime-22"
$Report = "$Work\report"
```

Then the first line below, and the workloads of the evening:

```powershell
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

# The times as in daily use, without the CPU cap.
$Free = "qa\phase_bench.py", "run", "--without-cpu-cap", "--build", "reference=$Reference", "--build", "end=$End", "--out", "$Work\free"
& $Py -I -B @Free --only mcp-drive --only desktop-demo
```

## 5. Voice, by hand

This takes about ten minutes for each build. It is the one step that needs a key, the internet and your microphone, so
the kit never does it. Skip it if you do not want that: voice then stays open. The voice that moved into the Rust worker
is cloud voice, and Windows has no voice without a provider.

- Cloud voice connects to the provider you pick and bills your account. While nobody speaks, Vayun sends no sound, only
  its rules from time to time. Do this in a quiet room: a noise it takes for speech is sent.
- A key that you type into Vayun is stored in the Credential Manager of Windows, as in normal use, and stays there.
- The local speech models are downloaded once from GitHub into `.cache\vayun\voice` in your user folder. Both builds use
  the same files.

Open each build with a profile of its own, first `$Reference` and then `$End`, and no other Vayun. A new
window needs the names of step 4 first. `look` reads the counters of the Vayun that is open. It starts, changes and ends
nothing, it sets no limit, and it saves nothing.

```powershell
$Build = $Reference; $Name = "reference"      # The second time: $End and "end"
$Own = "$Work\voice\$Name"
New-Item -ItemType Directory -Force $Own | Out-Null
$env:VAYUN_HOME = $Own; $env:VAYUN_MCP_FILE = "$Own\mcp.json"; $env:WEBVIEW2_USER_DATA_FOLDER = "$Own\webview"
Start-Process "$Build\vayun.exe"
```

1. Finish the welcome window with the same choices for both builds, and with "Dictation". Open the bar, wait a minute and
   run `& $Py -I -B qa\phase_bench.py look --seconds 60`. This is voice off.
2. Click **Voice** in the bar, pick the same provider for both builds, leave every box unticked and click
   **Turn on cloud voice**. Wait a minute, say nothing and run `look` again. This is silent voice.
3. Click **Turn off cloud voice**, wait a minute and run `look` a third time.
4. Choose **Quit Vayun** from the menu of its icon next to the clock. Run
   `Remove-Item Env:VAYUN_HOME, Env:VAYUN_MCP_FILE, Env:WEBVIEW2_USER_DATA_FOLDER`.

Write the tables of both builds next to each other. In the first two, CPU, memory, handles and threads should be lower in
the end build. The third table of a build should be close to its first one: what voice took is given back. One reading per
build is a look and no proof, unlike the five blocks of the other workloads.

## 6. Compare

A new window needs the names of step 4 here too.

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

## 7. Clean up

```powershell
git worktree remove --force "$Kit\..\vayun-70aabdfa"   # Phase 2: vayun-1914c1e5
Remove-Item -Recurse "$Work\trial"
Remove-Item -Recurse "$Work\voice"               # Settings of the two builds of step 5
Remove-Item -Recurse "$Kit\build\bench-window"    # The test window. Step 1 says how to build it again.
Remove-Item -Recurse "$Kit\build\vayun-phase-*"   # Only there when Windows still had a file of a run in use.
```

Keep `$Work\reference` until the phase is accepted. Every fix is compared with that same folder.
