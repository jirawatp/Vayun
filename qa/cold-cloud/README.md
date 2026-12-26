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
