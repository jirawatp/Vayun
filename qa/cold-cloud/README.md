# Windows Cold Start and MCP Handoff

## Cold Start

The Windows app previously created three WebViews before publishing
the MCP endpoint. The bar, shortcuts, ring and tray still start first.
The guide ink now loads on its first mark. A disabled mascot loads when
enabled. The app keeps the latest frame, coalesces duplicate requests
and checks current visibility after creating each WebView. A mascot that
is enabled at launch is still created at startup. The bar reads settings
and platform together and reuses them for key hints and platform setup.

The [same probe](../bench_remote_demo.py) measured new processes with
empty app and WebView profiles. It ran nine Dry tasks on a single MCP
connection, checked two reads and four displayed steps per task, stopped
the isolated desktop and checked for leftover processes. No automation
was directed to other applications. Windows caches and antivirus were
left unchanged. The launcher was the same binary in both trials.
Process creation and publication of the connection file are separate
measurements. The latter is the desktop endpoint metric used in
[the previous comparison](../status-handoff/README.md). It does not
measure the first painted pixel. The intentional launch gap is excluded.

A comparison on this machine must distinguish the first execution of a
newly linked file from a new process for a previously run file. Both use
fresh profiles. The process timestamps are converted to durations and
no process identifiers are saved. A single sample cannot attribute delays
to a particular program. The original baseline attempt stopped on an MCP
assertion. We added numeric stage timings, retained the checks and ran
again with a new profile. No unsuccessful trial is counted as a success.

### Intermediate build with deferred overlays

| Metric | [a013aea0](../status-handoff/demo-after.json) | [Deferred overlays](first.json) |
| --- | ---: | ---: |
| Windows process creation, ms | 28134.80 | 28088.32 |
| After process creation to endpoint, ms | 19570.01 | 10100.75 |
| Desktop to endpoint, ms | 47704.81 | 38189.07 |
| MCP launch to idle, ms | 20195.14 | 2791.54 |
| First task, ms | 4129.00 | 2376.17 |
| Warm median, ms | 2683.84 | 2376.85 |
| Warm p95, ms | 4169.26 | 2974.51 |
| Idle private memory, MiB | 234.87 | 148.24 |
| Sampled peak private memory, MiB | 288.38 | 202.12 |
| Sum of peak commit, MiB | 317.00 | 214.63 |
| First task CPU, ms | 437.50 | 296.88 |
| Eight warm tasks CPU, ms | 3046.88 | 2171.88 |
| Tree CPU through last sample, ms | 7140.63 | 3578.13 |
| Desktop processes at first snapshot | 9.00 | 7.00 |
| MCP close, ms | 5.55 | 4.83 |

Desktop readiness improved by 9.52 seconds on the first launch. Nearly
all of the gain came after Windows process creation. The creation call
still took about 28 seconds. The new probe observed the Windows process
birth about 1.37 seconds after the initial request. Publication of the
endpoint includes WebView startup. The desktop still had to complete
nine actual MCP requests with no Python child observed in any sample.
The standalone MCP launcher did not change. Its launch latency varied
and should not be attributed to the new desktop code.

Two repeat attempts with just these changes completed startup in
10.67 and 10.48 seconds but failed on task six. A regression test
showed four renders during remote admission including a transient prompt.
We kept the five-second admission deadline and now update the view
once when starting a new task from idle. Confirmation, Stop and other
interactive states still render as they occur. The following measurements
use the revised controller. Windows restarted between the earlier and
final builds. Cache, scheduling and background load can affect the results.

### First execution of the final build

| Metric | [a013aea0](../status-handoff/demo-after.json) | [Revised](ready.json) |
| --- | ---: | ---: |
| Windows process creation, ms | 28134.80 | 36258.28 |
| After process creation to endpoint, ms | 19570.01 | 10144.27 |
| Desktop to endpoint, ms | 47704.81 | 46402.56 |
| MCP launch to idle, ms | 20195.14 | 1038.36 |
| First task, ms | 4129.00 | 2366.58 |
| Warm median, ms | 2683.84 | 1194.94 |
| Warm p95, ms | 4169.26 | 3565.57 |
| Idle private memory, MiB | 234.87 | 150.27 |
| Sampled peak private memory, MiB | 288.38 | 197.56 |
| Sum of peak commit, MiB | 317.00 | 205.22 |
| First task CPU, ms | 437.50 | 359.38 |
| Eight warm tasks CPU, ms | 3046.88 | 1953.13 |
| Tree CPU through last sample, ms | 7140.63 | 3640.63 |
| MCP close, ms | 5.55 | 5.21 |

### Fresh profiles with previously executed binaries

Both runs must complete the same nine requests, return the same two
completed reads per task and leave no child behind. The desktop endpoint
time and its component after process creation must beat the previous
fresh-profile run in addition to comparing newly built binaries above.
Both runs kept the mascot switched off. These figures do not estimate
the startup cost of an enabled avatar.

| Metric | [a013aea0](before.json) | [Revised](repeat.json) |
| --- | ---: | ---: |
| Windows process creation, ms | 52.42 | 42.89 |
| After process creation to endpoint, ms | 20414.77 | 9089.68 |
| Desktop to endpoint, ms | 20467.19 | 9132.57 |
| MCP launch to idle, ms | 17230.33 | 5612.77 |
| First task, ms | 4156.42 | 2092.99 |
| Warm median, ms | 2385.64 | 1204.01 |
| Warm p95, ms | 4750.87 | 2970.28 |
| Idle private memory, MiB | 257.21 | 149.35 |
| Sampled peak private memory, MiB | 298.13 | 200.86 |
| Sum of peak commit, MiB | 331.16 | 206.11 |
| First task CPU, ms | 546.88 | 296.88 |
| Eight warm tasks CPU, ms | 2390.63 | 1734.38 |
| Tree CPU through last sample, ms | 5796.88 | 3515.63 |
| MCP close, ms | 5.34 | 3.76 |

## Cloud Handoff on Windows

[Offline preflight](../bench_cloud_handoff.py) runs one real desktop and
one MCP Handoff connection with a new profile. The build of 14d66e4b uses
Python for this request. The new build has a Rust text planner. Both
runs use `VAYUN_NATIVE_CLOUD_HANDOFF=1`, a fixed test model name for
OpenAI, a blank environment value that shadows the credential store,
and the same MCP launcher. No task policy, Demo override or automatic
approval is present. A report requires exactly five distinct failures
for a missing credential, no steps, a matching final status, the expected
number of Python workers after each request and no remaining processes.

This measures the cost of opening Handoff and rejecting a task before
sharing data. It is not a measure of cloud inference speed, paid API
availability, or action accuracy. Mocked provider responses cover the
JSON request and response formats, cancellation, refusal, protected text,
the limited action vocabulary and the required read after input.
No live provider, screenshot, click or keyboard input was used in this
comparison.

| Metric | [Python](cloud-before.json) | [Rust first execution](cloud-fixed.json) | [Rust repeat](cloud-repeat.json) |
| --- | ---: | ---: | ---: |
| Windows process creation, ms | 51.29 | 28469.92 | 53.15 |
| Desktop to endpoint, ms | 11229.89 | 39743.32 | 11828.38 |
| After process creation to endpoint, ms | 11178.61 | 11273.41 | 11775.24 |
| MCP launch to idle, ms | 360.33 | 457.71 | 359.53 |
| First request, ms | 21975.17 | 2363.40 | 2356.83 |
| Warm median, ms | 1783.47 | 1189.68 | 1471.79 |
| Slowest of four warm requests, ms | 3570.26 | 1791.56 | 2378.89 |
| Sampled peak private memory, MiB | 218.10 | 186.89 | 183.82 |
| Sum of peak commit, MiB | 247.91 | 193.04 | 194.09 |
| First request CPU, ms | 2312.50 | 328.13 | 406.25 |
| Four warm requests CPU, ms | 796.88 | 937.50 | 703.13 |
| Total CPU at last sample, ms | 4921.88 | 2890.63 | 2890.63 |
| Peak Python worker count | 1.00 | 0.00 | 0.00 |
| MCP close, ms | 7.71 | 39.02 | 583.02 |

Compare the first and last columns for fresh processes of previously
executed files. The middle column includes the first Windows launch of
the new file. These are individual trials. Windows scheduling and file
scanning were left in place. Peak private bytes are snapshots across
the desktop and MCP process trees. Sums of per-process maxima can
include peaks at different times. CPU times cover processes observable
at the indicated snapshots. The first and warm intervals exclude the
31-second deliberate gap between starting the desktop and the launcher.

The first key check improved from 21.98 to 2.36 seconds. The median
of the following four fell from 1.78 to 1.47 seconds. The matched Rust
run sampled 34.28 MiB less peak private memory and removed the Python
worker. Two wall-clock timings regressed. Desktop readiness took 0.60
seconds longer and MCP shutdown rose from 7.71 to 583.02 milliseconds.
On the first execution of the candidate the four warm calls used
937.50 ms of CPU compared with 796.88 ms on the baseline. The launcher
binary was unchanged. These samples are insufficient to attribute
the variance or declare performance parity across all stages. Keep
the cloud preview opt-in pending further measurements and live validation.

### Reproduction

Use separate staged Windows release builds with the runtime and native
Drive. Run one probe at a time from the project root under the Windows
Job Object limits. Use an unused output name each time and leave at least
31 seconds between runs. The probe enforces the desktop to launcher gap.
In a standalone invocation the repository's guard applies its own limits.
The numbers in this report were collected under the stricter parent job.

```powershell
& bridge/.venv/Scripts/python.exe -I -B qa/bench_remote_demo.py --exe src-tauri/target/release/vayun.exe --mcp build/launcher/vayun-mcp.exe --expect-native --out build/demo-sample.json
```

For the cloud preflight use the following command with `--expect python`
on the baseline and `--expect rust` on the candidate. The argument is an
assertion about the implementation selected by the desktop.

```powershell
& bridge/.venv/Scripts/python.exe -I -B qa/bench_cloud_handoff.py --exe src-tauri/target/release/vayun.exe --mcp build/launcher/vayun-mcp.exe --expect rust --out build/cloud-sample.json
```

### Failed attempts and limits

The [job log](jobs.csv) includes failed and stopped jobs. The first
baseline guard compared the packaged file against a development build
with a different NSIS marker. It stopped before launch. Redirecting the
Windows system profile folders also failed during startup. We used the
same isolated Vayun and WebView folders as the Demo probe. A second
attempt exceeded the probe reader's ten seconds. The final reader waits
up to 90 seconds for the terminal result on both backends. The app's
admission deadline is unchanged. A trial of the initial Rust version
returned the correct first failure but declined task two. A regression
test reproduced the missing mandatory `detail` field in the failure
event. The fixed worker sends an empty string when it has no further
information. No incomplete run contributes timings to the tables.

Each build, installer, benchmark and suite ran by itself with a Windows
Job Object CPU rate cap of 10%, aggregate commit limit of 1,920 MiB and
a 32-process limit. The earlier Rust recheck reached the guard's
900-second timeout. Its peak was 1,274.7 MiB. A later run completed
after Windows restarted. The counters do not identify the cause of the
earlier loss of responsiveness. Windows denied the first launch of the
verified installer. The same file subsequently installed successfully
without changing antivirus or access settings.
