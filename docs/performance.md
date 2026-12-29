[← Vayun](../README.md) · [All guides](README.md)

# Local execution and performance

## Rust migration phase comparisons

Measure each phase from its own original version through its completed
version. Only these pairs determine performance acceptance. Checks during
a phase document behaviour and help investigate changes. Older reports
below retain their historical methodology, including comparisons to
intermediate builds. Do not carry those extra comparisons into a phase
decision.

| Phase | Original version | End version |
|---|---|---|
| 1 · Python | [`70aabdfa`](https://github.com/jirawatp/Vayun/commit/70aabdfafb1513f54b5112568661c4c000f26b0c), immediately before the first Rust Handoff port | Fully functional build with no Python runtime, extensions or fallback. Pending. |
| 2 · C# | [`1914c1e5`](https://github.com/jirawatp/Vayun/commit/1914c1e5168b2acd054f0b2a4dd48a9870348100), immediately before the first C# removal | Fully functional build with the Windows helpers migrated to Rust. Pending. |
| 3 · TypeScript and WebView | Version immediately before replacing the UI | Fully functional native Rust UI and runtime |

Freeze the actual source revision, executable and dependency identities,
settings, workloads and raw reports at each start. Keep cold startup, first
request, warm operations, shutdown and resource counters separate. The
[phase requirements](rust-migration.md#functional-checks-and-phase-benchmarks)
apply to the complete process tree. When the test harness changes, repeat
the same workload for both versions with the same pacing. Use the original
phase source for the repeat. Preserve the existing data separately.

Every value of the end version must be better than the same value of the
original version, for every workload on its own. As good as before is not
enough. The one exception is a value that cannot get better, such as zero
external requests. It must then be equal, and the report names it.

The [Rust checker](../native/phase-check/README.md) pins the Phase 1
[Drive](../qa/drive/70aabdfa.json), [Handoff](../qa/handoff/70aabdfa.json)
and [Decision](../qa/decision/70aabdfa.json) reports. Each covers five
rounds of a scripted app. The [Handoff repeat](../qa/handoff/70aabdfa-repeat.json)
is recorded separately. The newer [07 package](../qa/windows-runtime/surface-07.md)
is intermediate evidence. It cannot serve as the original for Phase 1.

The archived MCP data alone cannot qualify desktop startup, window input,
Agent, voice, frame streaming or whole-application resource use. Where
equivalent measurements are missing, run the original and completed builds
under the same controlled conditions after the migration. Track features
without an original equivalent separately. Keep installation on hold until
the phase checks pass.

### Compare two builds on a PC

`qa/phase_bench.py` runs the same synthetic work on the original build and the end build of a phase, on one Windows 11 PC,
and gives every metric of every workload its own verdict. The [steps with their commands](../qa/windows-runtime/phase-bench.md)
include how to get both builds without installing them. `scripts/tests` covers the rule, the bookkeeping and the work
itself, with invented counters. No measurement of a real pair exists yet.

**What it runs.** A block is four runs: original, end, end, original. A PC that slowly gets warmer or busier then hits
both builds alike. The default is five blocks per workload. Each run starts in a new settings folder and goes through a
cold start, 10 idle seconds, the same work at a fixed pace, the same work back to back, cancel, stop, a lost connection, a
close and a warm start. Program starts are at least 31 seconds apart.

Before the first block of each workload the kit starts each build once, up to its first requests, and uses none of the
times. After a restart the first program also loads what both builds share: parts of Windows, the browser and the files
that Windows then keeps in memory. Neither build pays for that in a measured run. The end build goes first, as in the last
two runs of a block, so the first block follows the same as every other block. What goes wrong in these two starts counts:
a failure, a process left behind and a connection past this computer. The kit prints them, and each report holds its own
one under `untimed`.

So "cold" means a new process and a new profile on a PC where this build ran before. The file cache of Windows is not
emptied. The first start after a restart takes longer, and the kit does not measure it.

| Workload | What runs | At `70aabdfa` |
|---|---|---|
| `mcp-handoff`, `mcp-drive` | `vayun.exe --mcp` against a scripted app | the same command line |
| `mcp-decision` | checked plans with mock choices, and pictures whose age is known | the same command line |
| `desktop-demo` | the desktop app in Demo with one MCP client that shows forms | the same, with `VAYUN_FAKE=1` |
| `window` | the whole desktop app, in dry mode, looks at a [small window of the kit](../qa/bench-window/main.rs) | the same. It did not ask before it looked, the newer builds do, and the kit says yes at once |
| `question` | a question on the bar of the Demo | the same, asked by the kit without an MCP process |
| `worker` | the scripted Agent and Drive on the worker's own pipe | the packaged `python.exe -m openskydive_bridge`, which became `vayun.exe --native-bridge` |
| `driver-pipe` | empty transactions with the packaged driver | no counterpart, so for Phase 2 only |

Other test commands, such as `qa/bench_ui_demo.py` and `bench_local_visual.py`, need a test binary of the core that no
installation of `70aabdfa` has. They measure one build and stay diagnostics.

The [table point by point](../qa/windows-runtime/phase-bench.md#what-is-measured) says which workload gives which metric, and
what stays open. Voice is the one point measured by hand: `look` reads the counters of a Vayun that a person has opened.

**The verdicts.** Every end run is paired with every original run of the same workload, and the kit looks at all those
differences. It takes the range that holds the real difference with at least 95% confidence. The range comes from
counting orders and assumes no bell curve. From seven runs per build on, a single odd run cannot move it far. With fewer,
one is enough to turn a `pass` into `inconclusive`.

| Verdict | In plain words |
|---|---|
| `pass` | The whole range says "better". A value that cannot get better also passes, when every run of the end build is there: one process, or no GPU use and no growth. |
| `no gain` | The range says "not worse" but reaches "the same". |
| `fail` | The whole range says "worse", by however little. There is no tolerance. A failed run, a process left behind or a connection past this computer in the end build fails too. A failed run counts even when the kit was stopped after it and started again. |
| `inconclusive` | The range includes both "better" and "worse". More blocks make it narrower. |
| `noisy` | The same, and one build disagrees with itself: the middle half of its runs is spread over more than a quarter of the median. Quiet the PC first. |
| `missing` | A counter was unavailable in a run, or read zero for a running program. Or there were too few runs, or the original build had a failed run. |

Only `pass` counts. Everything else blocks. Two builds that are equally fast but vary from run to run usually end as
`inconclusive`, and two that give the same count as `no gain`. The phase requirement asks for a better value, and neither
shows one. Such a row needs an improvement, or a decision by a person that this value cannot get better. The kit does
not make it.

Latencies have two rows, `median` and `p95`. With up to 20 samples in a run, `p95` is its slowest one. A start, a close, a
peak and the growth over the cycles exist only once per run. They have `value` and `worst`, the worse of the two runs of
each block, so that a leak in a few runs is not lost behind the others. A `worst` row has only five values per build by
default, and four are the least for a verdict. With 52 to 73 rows in most workloads a chance `fail` can happen: each has up to a
2.5% chance when nothing changed. Measure again into a new folder and keep both reports.

**Limits of the numbers.**

- Everything shares the 10% CPU cap of the [Windows test limits](../native/guard/README.md), so times are longer than
  in daily use. They compare two builds and say little about either alone. `run --without-cpu-cap` measures the same
  without that one limit, into reports of its own. `summary` puts its times next to the others.
- Two runs of the same program differ too. `run --itself` puts one build in both places and shows by how much, for every
  metric. That is never a verdict, and it does not soften one: the rule stays the same.
- `cpu_active_percent` and `gpu_active_percent` are taken at a fixed pace. Back to back, a faster build would look busier
  because it finishes more. When a build cannot keep the pace, both are `missing`.
- Windows adds up CPU time in steps of about 16 ms. A small program can show 0 for its start or its idle window. Only a
  `cpu_total_ms` of zero counts as a broken counter.
- `io_read` and `io_write` are what Windows counts per process: files, pipes and devices together. `net_bytes` is counted
  by the kit at its end of the loopback connection. `net_remote` is looked up at each reading, so it can miss a
  connection that lives for less than that. It covers TCP only.
- `private_peak` is the peak commit of the whole process tree. `ws_peak` is the sum of each process's own peak.
- In Demo, both builds hold an observation for one second. `observe_ms` of `desktop-demo` includes it. The scripted
  Agent steps have slightly different pauses in the two builds, so the kit does not time them there.
- `start_cold_ms` and `start_warm_ms` end at the first answer to a client. In `desktop-demo` they end when the app has
  published its connection for MCP clients. That says nothing about what is on the screen by then.
- `approval_ms` ends when the question reaches the MCP client. In `worker` it runs from the start of a task to its first
  question. `shown_ms` ends when the bar's page has drawn the question, two frames after it was put there. A short fade
  can still go on then. The page tells it over the DevTools port of its browser, which only this workload opens.
- `picture_age_ms` is read out of the picture: the window paints the time into itself about every 16 ms. The age runs until
  the MCP client has the picture. `observe_new_ms` is for a window that has just changed and `observe_ms` for the same
  picture again. A build may answer that one without a second picture.
- The names in the window are counted once per run, in the first observation, because a build may leave out later what has
  not changed. `labels_missed` counts a name that neither its list of controls nor its text recognition has.
- `net_requests` counts the messages of the MCP process to the app. The answers are in `net_bytes`.

**What it cannot show.** Streaming a window or reading one of a person's, real input, voice, live models and the installer
need a prepared PC and a person. The kit prints that list with every result. Until those have evidence of their own, a
phase is not accepted, even when the kit reports only `pass`.

## Native Agent and background input

The [Windows comparison](../qa/windows-runtime/surface.md) separates MCP cold
start, warm calls and shutdown from synthetic Agent planning and blocked
background input. Process-count failures invalidate a benchmark even when
the expected replies arrive. A successful protocol negotiation alone does
not qualify a window for input.

## Windows desktop startup

See the [packaged Settings and frame tests](../qa/local-frames/README.md)
for a separate comparison of three validated window packets, and for what asking about the optional
local model cost while the app still had a Python runtime. Settings now only
names the switches that are on, without a probe.

Windows creates the bar and native edge strips before advertising MCP.
It also creates the mascot at startup when it is enabled. A disabled
mascot waits until the user enables it, and the full-screen guide waits
until its first mark. Both replay the latest bar state after loading.
This saves idle WebViews at the cost of first-use initialization.

At rest nothing polls; the update check looks at the clock once an hour.
The bar's page has no timer unless a task runs or has just ended, and
draws nothing while its window is hidden. Glide is the one picture that
draws all the time, at the screen's rate, until its window is hidden; a
personal mascot draws only when its picture changes. On Windows the app
keeps two async threads, however many processors the computer has, and
work that blocks gets a thread for as long as it takes.

The [paired Windows probes](../qa/cold-cloud/README.md) distinguish
process creation, connection file publication, first task and repeated
tasks. Compare a first execution against another first execution.
The harness records elapsed durations only. Its normal release probe
does not flush caches, change antivirus settings or restart the installed
app. The quotas apply to the whole benchmark job.

The [follow-up on Windows](../qa/cloud-default/README.md) runs the same
five checks and records the Windows process exit timestamp separately
from the time at which the caller returns. After the first launch, three
fresh desktop processes reached the endpoint in a median of 10.39 seconds.
The median time from closing stdin through waiting and checking stderr
was 4.99 ms. One client still took 577.32 ms, of which 575.90 ms elapsed
after the process had exited. These medians describe this host and CPU
limit. A newly built executable can take much longer on first launch.

## Windows cloud Handoff preflight

The [keyless comparison](../qa/cold-cloud/README.md#cloud-handoff-on-windows)
uses the same release launcher, a new isolated profile per trial and one
MCP session for five requests. The desktop must reject every request
before a provider call or desktop operation. After the first request
the earlier Python backend retained one process. The Rust one
retained none in the samples. In matched runs the first rejection fell
from 21.98 to 2.36 seconds and peak private memory from 218.10 to 183.82
MiB. Desktop readiness and MCP shutdown took longer in that pair.
The original preflight excluded paid inference and real input.

## Windows MCP process creation and memory

The [single-client measurements](../qa/compact-drive/README.md) now separate
Windows process creation, MCP discovery, the first tool request and repeated
work. On this machine the repeated desktop command used 2,888 KiB private
memory after 128 tasks, down from 3,948 KiB. Its launch was 78.86 ms versus
73.97 ms. The optional stdio launcher used 2,488 KiB on a later repeat but
took 437.95 ms to start. Most of that time elapsed before the subprocess
and pipes were ready. Keep the desktop command for frequent launches.
The report also covers the first run after building and slow samples.

## Windows foreground Drive with Decision and Vision

The [offline comparison](../qa/visual-drive/README.md) uses one MCP
client for 128 tasks per build. The median times for the scripted
built-in, external and visual plans changed from 3.34, 5.25 and 7.63 ms
to 2.76, 4.45 and 6.51 ms. The fixtures omit network latency, physical
input and real window capture. The initial launch cost increased from
606 to 2,676 ms. A separate repeat launch took 62 ms. The scripted
warm Drive read grew by 0.011 ms. Private memory after 128 tasks
increased by 132 KiB, remaining flat across snapshots from task 8.
The measurements do not establish a general performance improvement.

## Windows voice status

The packaged voice status check ran against a temporary profile with
neither speech model present. One interpreter probe returned 135,013,862
missing bytes in 149.231 ms. The in-process Rust check returned the same
result in 0.475 ms on the first call. The median of 30 further calls was
0.172 ms and p95 was 0.311 ms. The original process was launched only
once. No microphone, model, credential or network operation was required.
These figures cover only the setup check.
See the [test commands](../qa/foreground/README.md).

## Foreground Drive on Windows

The [foreground measurements](../qa/foreground/README.md) separate first
launch of a new release, new processes started from an already-used file,
warm operations, and an authorized visible-window MCP check. In the accepted
build the first scripted task took 2.777 s, including 2.763 s until process
creation returned. The in-process Drive worker avoids a new bridge process
for each task. The Windows driver starts with the task, while the first question is on screen, and one driver
serves the whole task. Tasks of a connected agent that follow each other within 10 seconds share it, because there nobody
reads a question while a new one starts. A [test](../src-tauri/src/app/handoff/route/whole_path/counts.rs) counts its
starts and requests.
Warm foreground actions include the test client's stability and approval
checks. Some repeated operations and working-set samples increased.

## Agent and Desktop Driver on Windows

The [Agent and driver measurements](../qa/native-agent/README.md) cover
three separate paths. A four-step scripted task and a simulated Drive read
exercise the protocol of the worker. A separate read-only probe opened the C# driver
of that time and timed empty transactions. Each path has one fresh process
per implementation. Warm samples reuse that process. The measurements include
neither a model request nor the cost of capturing or interacting with a window.

## Rust MCP in the desktop app

The source build runs Rust for `vayun --mcp`, including Drive, Handoff and
Decision requests. The [cutover measurements](../qa/cutover/README.md) compare
the desktop command with the earlier Python-backed executable, and the
[update and idle checks](../qa/cutover/idle.md) the installation after it. Optimizing
the remaining latency and memory counters is a separate step.

On Windows, use `bridge\.venv\Scripts\python.exe scripts/test_windows.py release-sample`
to check an existing release executable with one trial each for Drive and
Handoff. Build the [Windows installer](building.md#windows-setup-exe) once, which stages its files,
before using `handoff`, `drive` or `decision` to rebuild and run through that
workload. The `launcher` suite builds the smaller standalone program. Each
paced run waits at least 30 seconds after initialization before launching
another client. The separate `--stress` mode uses many launches in quick
succession and compares Rust with two archived Python reports. Do not use it
on machines affected by overlapping antivirus scans.

### Historical measurements

The following MCP experiments predate the cutover. Their feature flags,
Python build instructions and promotion decisions describe the older
revisions. Use the commands above for current builds.

## Rust handoff experiment

The original Windows x64 comparison built a Python-backed desktop app and a
Rust candidate with the same frozen assets, dependencies, Rust flags and
Windows job limits.

The harness runs [protocol checks](../qa/check_mcp_handoff.py) and
[timing trials](../qa/bench_mcp_handoff.py) sequentially. It uses an isolated temporary home,
a fake authenticated loopback app, generated dry tasks and a pipe client. The Rust process gets
a nonexistent bridge directory. Both builds use the same arguments, `--mcp --tools handoff`.
The tool names, instructions and schemas must match the [original contract](../protocol/mcp-handoff.json).
The Windows test job caps CPU at 10% and committed memory at 1,920 MiB across all its descendants.
Older measurements used up to 2 GiB as noted below.

Each of five trials starts four fresh servers one at a time. Startup ends after initialize
and tool discovery. The first status call includes authentication. After 250 ms at one, two
and four connected clients, sample the whole server trees. Run 30 warm status calls and eight
detached dry task starts with a stop after each. Sample during the last active task and after
its stop, then while a ninth blocking handoff is pending. Close the pipes in reverse order.
After 250 ms look for remaining processes, including children of vanished parents. No commands
may be retried. Timings include local stdio and scheduling. This measures fresh processes with
a potentially warm OS cache. It does not measure desktop input, app startup or model latency.

### Compact Windows release

After reproducing both regressions, the experimental build applies
[per-package size settings](../src-tauri/native-release.toml), routes native MCP before
desktop context creation and shares a single authenticated socket between reader and writer.
It keeps unwinding, the WebView and the existing feature set. These are paired measurements,
not an attribution of the improvements to any individual change.

| Five rounds each | [Default](../qa/handoff/before-tuning.json) | [Previous Rust](../qa/handoff/before-tuning-native.json) | [Compact Rust](../qa/handoff/compact.json) |
| --- | ---: | ---: | ---: |
| Executable bytes | 15,017,472 | 17,014,272 | 12,585,472 |
| First status median / p95 ms | 3.627 / 5.045 | 3.528 / 4.142 | 1.386 / 1.852 |

Compact Rust started in 73.53 ms at the median against 752.16 ms for the default.
Four idle clients used 9.70 MiB private memory against 197.61 MiB. No processes remained.
The unmodified handoff comparator passed against both the frozen release and the fresh
default sample. The guarded build peaked at 1,428.8 MiB. Full GUI, desktop, safety and
installer gates remain open. Earlier failed runs are retained below.

### Size of the Windows programs

The scripts for Windows build both programs with [`native-release.toml`](../src-tauri/native-release.toml).
These sizes come from cross builds for `x86_64-pc-windows-gnu` in a Linux container, each source with its own
official options and the pages in the program, stripped of symbols. They compare the sources with each other.
They are not the sizes of the Windows release, which another linker makes.

| Bytes | 70aabdfa | 1914c1e5 | 609ebea | With the steps below |
| --- | ---: | ---: | ---: | ---: |
| `vayun.exe` | 19,021,824 | 19,731,456 | 20,807,168 | 10,334,208 |
| `vayun-mcp.exe` | none | 18,328,576 | 21,370,880 | 2,278,912 |
| Largest compiler process, MiB | 2,623 | 2,711 | 3,124 | 3,021 |

The last column also has the other changes listed in [optimize-23.md](../qa/windows-runtime/optimize-23.md). Together they
add about 40 KB to `vayun.exe`.
70aabdfa also holds a Python runtime and a C# driver beside its program, which this table leaves out.
The linker for Windows drops unused functions by itself, so the difference is smaller there. Real Windows builds had
15,017,472 bytes for `vayun.exe` of 70aabdfa ([record](../qa/handoff/70aabdfa.json)), 14,888,960 shortly before 1914c1e5 and
2,975,744 for its `vayun-mcp.exe` ([record](../qa/windows-runtime/surface-07/doctor-native-runtime-07.json)). A build that
imitates this with another linker (one section per function, unused and equal ones dropped) gave 11,573,248,
14,402,048, 15,590,912 and 10,118,144 bytes, the last one with one unit for the app as well.

| Step | `vayun.exe` after it |
| --- | ---: |
| Link the whole program in one step (`lto = "fat"`) | 12,485,632 |
| Leave out Tauri's permission lists for rules made at run time | 12,292,608 |
| Allow the pages only the Tauri commands they call and leave out the others | 10,635,776 |
| Hold the code of the agent's engine once | 10,456,576 |
| Compile the libraries in one unit each | 10,280,960 |

The [Demo](building.md#windows-demo-preview) is built the same way. Without Tauri's unused commands its program has
8,603,648 bytes in such a cross build, with them 10,105,344. `vayun-mcp.exe` has no pages. It contains none of these
commands with or without the setting.

Tried and left out: `lto = "thin"` (15,073,280 bytes after the first step, and more processor time), one unit for the
app as well (10,117,632, but slower JSON), level 2 or 3 for the app (2.5 and 2.8 MB more) and level `s` for every
library without a hot loop (0.1 MB less).

The last step runs at the level of the app, which is compiled for size, also for crates with a higher level. Loops that
the compiler turns into vector instructions by itself lose some or all of that there. A test program that calls
`vayun_vision` from code at level `z` was built with the options of a plain release build and with those of
`native-release.toml` (`x86_64-pc-windows-gnu` under Wine, median of 5 runs, ms):

| Loop | Without the last step | With it | Now |
| --- | ---: | ---: | ---: |
| Matrix product of the local locator, 128 patches | 60.7 | 234.6 | 60.6 |
| Its attention, 1,024 patches | 1,200 | 2,073 | 1,309 |
| Its pointer head, 256 patches | 401 | 1,152 | 454 |
| Differences of two full HD pictures | 0.81 | 1.31 | 0.80 |
| Full HD picture to 1280x720 | 10.3 | 12.1 | 12.1 |
| Packing 1280x720 as PNG | 24.4 | 29.9 | 29.9 |
| Grid of a full HD picture | 2.1 | 2.8 | 2.8 |

The first three name their vector instructions now ([`lanes.rs`](../native/vision/src/lanes.rs)), and the fourth is
never inlined into code of the app. The others would need the last step at level 3. That level belongs to the package
of the app, so it would make the app about 2.8 MB larger. Measure a hot loop in a build with `native-release.toml`.

### Windows x64 results on 25 December 2026

The [frozen release](../qa/handoff/70aabdfa.json) and [repeat](../qa/handoff/70aabdfa-repeat.json)
are the same pre-migration binary at `70aabdfa`. It was also the last accepted release.
The [Rust trial](../qa/handoff/native-handoff.json) ran between those two measurements.
All three reports contain raw per-trial samples and executable hashes. Timings show
median / nearest-rank p95 in milliseconds. Each column includes all five rounds.

| Operation | Python reference | Rust trial | Python repeat |
| --- | ---: | ---: | ---: |
| Startup and discovery, 20 | 1013.12 / 1155.04 | 94.12 / 110.63 | 850.88 / 980.40 |
| First status, 20 | 4.922 / 6.405 | 4.096 / 6.167 | 4.092 / 5.460 |
| Warm status, 150 | 2.650 / 4.164 | 0.115 / 0.245 | 1.848 / 3.131 |
| Start a dry task, 40 | 3.085 / 4.602 | 0.540 / 1.104 | 2.616 / 3.678 |
| Stop, 40 | 3.124 / 5.254 | 0.455 / 1.016 | 2.608 / 3.702 |
| Close, 20 | 172.394 / 224.854 | 6.388 / 16.227 | 145.164 / 181.015 |

| Resource, median | Python reference | Rust trial | Python repeat |
| --- | ---: | ---: | ---: |
| Private MiB, 1 client | 49.43 | 3.03 | 49.74 |
| Private MiB, 2 clients | 99.26 | 6.07 | 99.23 |
| Private MiB, 4 clients | 197.92 | 12.14 | 198.21 |
| Private MiB, 4 clients during a dry task | 197.92 | 12.14 | 198.21 |
| Private MiB, 4 clients after stopping | 197.92 | 12.14 | 198.21 |
| Private MiB, 4 clients waiting on a handoff | 197.92 | 12.14 | 198.21 |
| Cumulative CPU ms to 4 connected clients | 3562.50 | 140.63 | 3109.38 |
| Processes / threads / handles with 4 clients | 12 / 56 / 1748 | 4 / 28 / 680 | 12 / 56 / 1748 |
| Processes remaining after disconnect | 0 | 0 | 0 |
| Executable bytes | 15,017,472 | 17,014,272 | 15,017,472 |

The first additional client cost about 49.83 MiB of private memory on the original and
3.04 MiB in Rust, using differences of medians. Each Python connection had a launcher,
a Python worker and a console host. The trial had one Rust process per connection.
The raw counters include working set, sums of individual lifetime memory peaks and process
I/O including pipes. Summed peaks are upper bounds on simultaneous peaks. These counters
cannot isolate physical disk traffic. No GPU or end-to-end desktop measurements were taken.

**Keep the default build.** The [comparison](../qa/compare_mcp_handoff.py) exits with an error
on any increase in executable size, per-operation median or p95, or median or maximum of
any sampled counter against either reference. A faster startup cannot compensate for a
slower first call or larger executable. The candidate grew by 1,996,800 bytes. Its first-call
median and p95 were worse than the repeat. The machine had changing background load.
The first-call difference is inconclusive and blocks promotion. The next comparison must
also account for installed size after Python dependencies are actually retired.

An earlier timing pass on the same Python binary, before expanding the
active and cleanup samples, measured 701.20 ms median startup and 3.35 ms first status.
An early Rust build measured 76.27 and 4.98 ms respectively. The expanded test also
caught a missing cancellation response in the trial and a Python SDK diagnostic on a
late answer. The final checks require a cancellation response and no approval from a
late answer. An initial harness run failed when the process count omitted the Python
console host. That run contributed no timing sample.

### Repeat with the rebuilt default executable

After the background load decreased, the [normal release rebuilt from the same source](../qa/handoff/rebuilt-default.json)
and [the same Rust candidate](../qa/handoff/rebuilt-native.json) ran back to back, five trials each.
The newly built default executable matched the pre-migration size. The installed executable
was left untouched. The same comparator again blocked the change on size and first status.

| Metric | Default | Rust handoff |
| --- | ---: | ---: |
| Startup and discovery median / p95, ms | 673.05 / 701.17 | 76.02 / 82.92 |
| First status median / p95, ms | 3.215 / 3.825 | 3.361 / 3.993 |
| Warm status median / p95, ms | 1.540 / 2.014 | 0.084 / 0.148 |
| Dry task start median / p95, ms | 2.215 / 2.912 | 0.469 / 0.866 |
| Stop median / p95, ms | 2.043 / 2.932 | 0.399 / 0.517 |
| Shutdown median / p95, ms | 85.875 / 120.104 | 4.690 / 6.247 |
| Median private MiB at 1 / 2 / 4 clients | 49.61 / 99.20 / 198.30 | 3.03 / 6.06 / 12.12 |
| Median cumulative CPU ms at 4 clients | 2468.75 | 109.38 |

This earlier candidate failed the per-operation check by 0.145 ms at the median.
See the [compact build](#compact-windows-release) and the newer combined build below.

## Rust Drive experiment

The original comparison built the Python release and then the `-NativeDrive` preview
(a build switch that no longer exists) with the same staged assets as the handoff test. The [current Windows runner](#rust-mcp-in-the-desktop-app)
builds only Rust MCP. The [Drive contract checks](../qa/check_mcp_drive.py)
exercise both filters together, invalid arguments, action translation, cancellation,
stale replies, reservations, forms, pause/resume, skip, disconnection and a synthetic
7 MiB image. The [benchmarks](../qa/bench_mcp_drive.py) do not operate a real desktop.

### Windows x64 results on 26 December 2026

Each of five rounds opens four fresh stdio servers against a private fake app, records
1, 2 and 4 client snapshots, and performs 30 warm status checks. The last client runs eight
cycles with a synthetic Notes window. Each cycle starts a task, observes, calls `act` with
the same literal click in both engines, verifies a one-step plan against a new text label,
finishes, then starts and stops a separate dry task. A final task is closed during an
unanswered observation. The fake app validates all 82 wire commands per round. Its
step replies carry small synthetic text blocks. It never executes the SDK strings.
The native proxy runs with an absent bridge directory.

The rebuilt default was measured before implementation. The original executable was
checked against its archived digest and run again after implementation, before measuring
the final candidate. Times show median / nearest-rank p95 in milliseconds. Startup,
first status and close each have 20 samples. Warm status has 150, all other times have 40.

| Operation | [Original](../qa/drive/70aabdfa.json) | [Rebuilt default](../qa/drive/default.json) | [Native Drive](../qa/drive/native.json) |
| --- | ---: | ---: | ---: |
| Startup and discovery | 727.723 / 865.170 | 940.446 / 1112.119 | 68.117 / 70.206 |
| First status including authentication | 3.452 / 3.877 | 4.561 / 5.895 | 1.258 / 1.694 |
| Warm status | 1.544 / 2.289 | 2.054 / 3.984 | 0.067 / 0.112 |
| Begin | 2.066 / 2.648 | 2.445 / 4.081 | 0.394 / 0.780 |
| Observe | 11.363 / 12.462 | 12.641 / 19.155 | 0.248 / 4.285 |
| Act | 11.511 / 12.275 | 13.044 / 17.068 | 0.251 / 0.433 |
| Run one checked click | 3.702 / 94.857 | 4.745 / 105.050 | 0.975 / 4.570 |
| Finish | 2.347 / 3.004 | 2.979 / 4.046 | 0.370 / 0.727 |
| Stop | 2.032 / 2.508 | 2.297 / 3.610 | 0.307 / 0.408 |
| Close | 102.990 / 128.733 | 136.319 / 173.112 | 4.282 / 4.991 |

| Process tree, medians unless indicated | Original | Rebuilt default | Native Drive |
| --- | ---: | ---: | ---: |
| Private MiB for 1, 2 and 4 connected clients | 49.70 / 99.65 / 199.22 | 49.78 / 99.28 / 198.64 | 2.68 / 5.33 / 10.53 |
| Private MiB during a task | 201.96 | 200.40 | 12.29 |
| Private MiB while awaiting a reply | 201.96 | 200.40 | 12.29 |
| Cumulative CPU ms at four clients | 2640.63 | 3406.25 | 78.13 |
| Processes, threads and handles at four clients | 12 / 56 / 1748 | 12 / 56 / 1748 | 4 / 28 / 644 |
| Remaining processes, max | 0 | 0 | 0 |
| Executable bytes | 15,017,472 | 15,017,472 | 12,786,688 |

One original start took 27.09 seconds. It is included in the raw observations and falls
above the 20-sample p95. The cause is unknown. Both comparisons also passed against the
rebuilt default independently. System load varied between trials.

The [same executable with handoff selected](../qa/handoff/drive-build.json) took
64.029 / 66.458 ms to start and 1.182 / 1.318 ms for first status. Four clients used 9.66 MiB
of private memory at the median. Both comparators passed their original and rebuilt
references, including every median, p95 and sampled resource maximum. The size comparison
covers the executable alone. Python remains in the app bundle. These checks cannot establish
driver latency, large-screen throughput, full application memory, long-term growth or
parity for features added in the [next experiment](#rust-decision-experiment).

## Rust Decision experiment

The Windows Drive server handles local status classification, remote status
checks and visual choices. See the [scope of the migration](rust-migration.md#decision-model-and-visual-actions)
and [data shared by a plan](privacy.md#decision-model-for-mcp-plans).

The original Windows comparison built the Python release and the `-NativeDrive` preview in
turn, ran the [wire checks](../qa/check_mcp_decision.py) and compared Decision, Drive and
Handoff separately. For this measurement
the same individual commands ran serially under the Windows job limits of 10% CPU and
up to 2 GiB aggregate committed memory, retaining each build and both pre-change baselines.
All scripted observations, approvals and model replies stay on the test machine.

### Windows x64 measurements on 26 December 2026

The [benchmark](../qa/bench_mcp_decision.py) starts four independent stdio servers per
round, one at a time. The fourth client runs eight tasks per round, each with three
four-click plans against the same fake app. Status text alternates between English
and Thai. The external status path checks the tree again after every reply. Each
visual action requires two matching 300 × 200 PNG captures and a fresh tree.
The fake app checks the entire sequence of 453 commands per round, including choices
1, 2, 1, 2 and an interrupted final request. The harness checks every result and
verifies that no measured child remains at teardown. Five rounds yield 40 plans per
case and 160 visual decisions per build. Values below are median / nearest-rank p95
in milliseconds. The first plan includes lazy initialization.

| Operation | [Frozen Python](../qa/decision/70aabdfa.json) | [Pre-change default](../qa/decision/default.json) | [Native](../qa/decision/decision-native.json) |
| --- | ---: | ---: | ---: |
| Startup and discovery | 675.65 / 698.79 | 678.22 / 733.68 | 65.81 / 68.76 |
| Four steps with local status | 6.61 / 93.04 | 6.79 / 92.81 | 3.11 / 11.54 |
| Four steps with external status | 10.92 / 12.16 | 10.85 / 12.62 | 5.82 / 8.12 |
| Four visual choices | 20.96 / 22.79 | 21.18 / 22.51 | 7.91 / 9.03 |

Four-server process trees at the final visual check, median across five rounds.
CPU time accumulates from launch through all three workloads. Working sets include
shared pages once per process.

| Counter | Frozen Python | Pre-change default | Native |
| --- | ---: | ---: | ---: |
| Private MiB | 201.80 | 202.44 | 11.44 |
| Working set MiB | 313.28 | 313.80 | 50.90 |
| CPU time in ms | 2843.75 | 2921.88 | 203.13 |
| Handles | 1752 | 1752 | 644 |
| Executable bytes | 15,017,472 | 15,017,472 | 13,103,616 |

The [first native pass](../qa/decision/decision-first.json) took 3.61 / 6.64 / 9.12 ms at the
median for local, external and visual plans respectively. The second pass prepares the
public schemas at build time, omits redundant generated titles from the Drive descriptions,
defers general path matching on standard Windows homes, and validates the provider once
per plan while checking exact saved settings on each transition. The active private median
fell from 12.00 to 11.44 MiB. Some counters moved in the other direction, including
p95 process close time (4.88 to 23.08 ms) and executable size (13,100,544 to 13,103,616 bytes).
The first [Drive](../qa/decision/drive-first.json) and [Handoff](../qa/decision/handoff-first.json)
passes are retained as well.

The final candidate passed all 209 [Decision](../qa/compare_mcp_decision.py),
165 [Drive](../qa/decision/drive-native.json) and 157 [Handoff](../qa/decision/handoff-native.json)
comparisons against each Python reference. Every counter is checked separately. The baseline
jobs used a 2,048 MiB limit. An intermediate single-codegen-unit build hit that limit and
failed with a stack overflow (Windows reported 2,048.1 MiB peak). The change was reverted.
The final build and checks used a 1,920 MiB guard to allow headroom. The successful final
native build peaked at 1,504.7 MiB. The benchmark jobs used at most 305.4 MiB on Python
and 109.4 MiB on the final native build. The [job report](../qa/decision/jobs.csv) also
records the initial compile error (a mutable step was required), a failing test for a
document switch before input, the failed build attempt and the paired check below.
The corrected code passed the compiler and the document-switch regression test.

After the comparison, a fresh default build restored the release folder and passed
the Handoff wire checks. Its executable measured 15,017,984 bytes, 512 bytes larger
than the pre-change default. It peaked at 1,492.9 MiB during the job. The archived
pre-change executable remains the baseline for these tables. The rebuilt default
has not been promoted or installed.

Only the Python builds supported these decisions before this change. The prior opt-in
Rust binary rejected them. [Drive](../qa/decision/drive-prior.json) and
[Handoff](../qa/decision/handoff-prior.json) also have measurements for the common
operations on that partial preview. In the first five-round comparison against that preview,
27 of 165 Drive and 29 of 157 Handoff counters increased. Drive startup p95 went from
65.79 to 95.58 ms and Handoff startup p95 from 68.58 to 99.91 ms.

### Alternating native preview comparison

To test the sensitivity to run order, the [paired runner](../qa/bench_mcp_preview_pair.py)
takes the previous and new native executables in that order. It runs the same workloads
six times per binary, swapping which one starts first on each round. Both sides used
the 10% CPU and 1,920 MiB memory limits. The tables and raw reports retain the earlier
runs as a separate comparison. No timings have been trimmed.

| Operation or resource | [Drive before](../qa/decision/drive-paired-prior.json) | [Drive after](../qa/decision/drive-paired-native.json) | [Handoff before](../qa/decision/handoff-paired-prior.json) | [Handoff after](../qa/decision/handoff-paired-native.json) |
| --- | ---: | ---: | ---: | ---: |
| Startup ms, median / p95 | 67.305 / 84.737 | 66.731 / 69.905 | 64.803 / 67.886 | 64.317 / 67.881 |
| Status ms, median / p95 | 0.067 / 0.118 | 0.081 / 0.229 | 0.080 / 0.202 | 0.068 / 0.137 |
| One-step plan ms, median / p95 | 0.941 / 4.951 | 0.896 / 5.471 | N/A | N/A |
| Stop ms, median / p95 | 0.306 / 0.590 | 0.310 / 0.591 | 0.327 / 0.595 | 0.335 / 0.642 |
| Active private MiB, median | 11.95 | 11.27 | 9.65 | 9.64 |
| Active CPU ms, median / maximum | 85.94 / 171.88 | 93.75 / 125.00 | 93.75 / 125.00 | 78.13 / 140.63 |
| Executable bytes | 12,786,688 | 13,103,616 | 12,786,688 | 13,103,616 |

The paired check returned exit code 1. Across all phases, 17 Drive counters increased
(size, seven timing statistics including stop, six read-byte maxima and three CPU medians).
Ten Handoff counters increased (size, six timing statistics and three CPU maxima).
The startup difference changed direction with run order. Several small timing differences
could be sampling noise. The strict gate still counts every increase and blocks promotion.

These timings exclude the real driver, approval delays, network and model inference.
They establish no model accuracy, GPU, long-session, full installer or live desktop result.
The default release still ships the Python runtime. The remaining
[release checks](rust-migration.md#functional-checks-and-phase-benchmarks) apply.

## Standalone MCP launcher

At the time of this experiment the desktop command still ran Python. The opt-in `mcp-launcher` build gives
an MCP client a separate Rust entry point, `vayun-mcp.exe --mcp`. It links the same
native Drive and Handoff server as the combined preview. It skips desktop startup
code and needs a running Vayun app for tool calls. The launcher does not install,
update, restart or reconfigure anything. Adding this executable alongside the app
costs extra disk space. The executable size measurement refers to the file started
by the MCP client, excluding the desktop app and packaged runtime.

The original Windows launcher suite ran Cargo tests and Clippy with `mcp-launcher`,
built the regular app with its runtime, checked the default Handoff protocol,
benchmarked all three workloads, then built the
[standalone executable](../scripts/build-windows-mcp.ps1), checked all three protocols
and benchmarked the same workloads. Each comparator rejects any increase against
either Python reference. The first split build used optimization level 2 for Vayun.
The current launcher uses `s` and eight code generation units for Vayun only.
Both keep the existing native dependency profile. The new Windows job limit is 1,920 MiB
of aggregate committed memory with a 10% CPU hard cap.

The following measurements used the individual commands in guarded jobs on Windows
x64, one at a time. They reuse the archived [Decision](../qa/decision/default.json),
[Drive](../qa/decision/drive-default.json) and [Handoff](../qa/decision/handoff-default.json)
Python samples and the frozen 70aabdfa references. They also compare the same
operations between Rust builds. Run [the paired benchmark](../qa/bench_mcp_preview_pair.py)
with both executable paths in order, passing `--decision` only if both support visual
choices. It alternates the order across six pairs per suite. The same checks apply to
all samples, including cold initialization, process teardown and maximum counters.

### Changes measured on 26 December 2026

| Report prefix in [qa/launcher](../qa/launcher/) | Reference and candidate | Drive higher / 165 | Handoff higher / 157 |
| --- | --- | ---: | ---: |
| `before` | 7f095c30 vs d476a606, both combined desktop binaries | 34 | 22 |
| `first` | 7f095c30 vs split launcher, less JSON copying and deferred regex work | 8 | 2 |
| `second` | 7f095c30 vs direct dispatch from each reader | 5 | 4 |
| `third` | 7f095c30 vs reusable small buffers, fewer timer wakes and optimization level 2 | 0 | 2 |
| `after` | 7f095c30 vs final launcher, including shutdown and deadline fixes | 4 | 2 |
| `current` | d476a606 vs final launcher, both supporting decisions | 2 | 3 |

For the original partial Rust preview (7f095c30), active Drive private memory
fell from 12.21 to 7.80 MiB across four clients and median process CPU from
125.00 to 62.50 ms. Startup fell from 65.31 to 37.68 ms. Four latency measurements
increased in Drive, including p95 close from 14.34 to 23.82 ms. Handoff status p95
and median task start also increased. This preview could not run visual choices.

The [combined Decision preview](../qa/launcher/current-decision-prior.json) and
[standalone launcher](../qa/launcher/current-decision-native.json) both completed the
same six trials including 192 visual choices per binary. Times in ms are median / p95.
Resource counters are medians across four server processes during the visual phase.
CPU time includes prior work in the trial.

| Metric | d476a606 | 4bd9c151 |
| --- | ---: | ---: |
| Startup and discovery | 64.43 / 66.80 | 38.25 / 44.72 |
| First authenticated call | 1.226 / 1.419 | 1.248 / 1.900 |
| Local status plan | 3.36 / 12.22 | 3.25 / 10.84 |
| External status plan | 6.48 / 8.28 | 6.28 / 8.46 |
| Four visual choices | 9.02 / 10.02 | 8.71 / 10.65 |
| Stop | 0.405 / 0.635 | 0.418 / 0.680 |
| Private memory MiB | 11.38 | 9.05 |
| Working set MiB | 50.89 | 40.41 |
| CPU time ms | 218.75 | 164.06 |
| Stdio executable bytes | 13,103,616 | 3,091,456 |

In the comparison with d476a606, eight of 209 Decision timings or counters rose.
They cover first call median and p95, begin median, stop median and p95, close p95,
external p95 and visual p95. Drive status median and begin p95 increased. Handoff
status median, start-task p95 and stop p95 increased. No measured process resource
counter rose in either final comparison with an earlier native preview.

Against both Python references the launcher passed all 209 [Decision](../qa/launcher/decision-native.json),
165 [Drive](../qa/launcher/drive-native.json) and 157 [Handoff](../qa/launcher/handoff-native.json)
comparisons. The five-round visual plan median fell from 21.18 ms on the pre-migration
Python build to 8.36 ms, and p95 from 22.51 to 9.95 ms. Private memory at the visual
phase fell from 202.44 to 9.02 MiB. No measured child remained after shutdown.

The alternating order matters for interpretation. In pairs 1, 3 and 5 the launcher
ran second. Its visual p95 was 11.61 ms versus 10.09 ms for the combined build.
In pairs 2, 4 and 6 the launcher ran first and its visual p95 was 8.91 ms versus
9.99 ms. Each subset has only 24 plans per binary. These splits are descriptive.
The gate always uses all 48 plans per binary, including the slowest observations.

### Same-executable control and decision

The `control` reports pass exactly the same 4bd9c151 executable as both arguments
with `--decision`. With identical SHA-256 hashes, 34 Drive, 20 Handoff and 59 Decision
counters were higher on the side labeled native. For example, the two visual p95
estimates were 9.02 and 10.96 ms. A single observation of a difference cannot
separate process scheduling and machine load from a code change. The control
cannot rule out a regression. All native comparisons remain subject to the unchanged
per-counter requirement. **Keep the launcher opt-in.** Before promotion, isolate
client time, loopback round trips and shutdown time and remeasure on an idle host.

The final revision releases the connection when the server exits, gives pending
disconnects, pauses and stops priority over a due poll, and still rejects expired
model and approval replies. The readers block outside the lock. Each processes one
bounded frame at a time, with one shared server to serialize transitions and replies.
Buffers over 8 KiB are dropped before the next read. A condition variable lets the
deadline thread sleep until an earlier deadline or shutdown. Only the settings path
is cached. Every transition still reads the saved settings.

The [counter list](../qa/launcher/increases.csv) retains every higher value by metric
and comparison. The [job summary](../qa/launcher/jobs.csv) includes failed attempts.
The first smoke test caught a regex mode incompatible with Unicode, corrected before
benchmarking. The Windows limit test initially expected exactly 2 GiB and now verifies
the lower cap in the child process. A local summary script first asked for p95
instead of the maximum CPU counter and was corrected to read the existing reports.
Each paired job with any increase exits with code 1. No samples were
discarded. The tests use a scripted app over loopback. They exclude the desktop app,
real driver, live keys, provider latency and accuracy, GPU and installer footprint.

## Rechecking the 13 latency increases

**Decision on 26 December 2026 — keep Rust opt-in.** The 24-pair measurement
met all 13 original timings against the simultaneously measured reference.
Two other timings rose. Only three of the original 13 were at or below their
earlier recorded values. An independent comparison to the preceding standalone
binary found higher resource counters. None of these checks can offset another.

The Windows [archive](../qa/latency/) identifies each executable by SHA-256.
In this section the reference is the combined Decision preview d476a606.
The old standalone is 4bd9c151. The selected standalone is fa2dfdc2. Both
standalones run the same offline workloads, including four clients, pending work,
shutdown, cancellation and synthetic visual choices. Separate protocol checks
cover link loss, ownership, invalid input, changes to permissions and late replies.
All test and build jobs ran serially under a 10% CPU hard cap and a 1,920 MiB
aggregate commit limit including descendants.

### What changed

The server borrows ordinary JSON-RPC envelope fields and status data and writes
Drive step commands directly. It still checks duplicate fields and keeps the
general parser for other valid envelopes. Each plan transition reads settings
again. A plan-local digest avoids repeated parsing of identical bytes. Changing
a setting without changing the file length still triggers a fresh parse.
The current observation is
still required. The server reuses a validated tree only after an exact match
and checks the current target. A profile with `VAYUN_HOME` uses its own endpoint
unless an explicit `VAYUN_MCP_FILE` takes precedence. The standalone executable
shrank from 3,091,456 to 2,988,032 bytes.

The process sampler checks Windows creation times when a PID could have been
reassigned. It keeps the known creation times after a parent exits so a real
surviving descendant still fails cleanup. An invalid sample counted a fifth
process with four clients. The comparison was rerun after fixing attribution.
See [the job history](../qa/latency/jobs.csv), including the failed run.

The measured file has SHA-256
`0ebfcc0302c7a29f56c447e7ed8594a6e9577c8489f99633378abdad12cad3cd`.
After discarding the last trial, rebuilding the selected source produced
`2a0172dcef2035dddf16a38a512326203ca372f5db861252428da790951ec8fa`.
The whole-file identity check failed. All 24 differing bytes were in the
PE file timestamp, three debug timestamps and the CodeView GUID. A separate
in-memory comparison located those fields through the PE directory and verified
every other byte matched. Both binaries were left unchanged. The reports retain
the original measured hash.

### Matched and historical comparisons

The [target checker](../qa/compare_mcp_launch_targets.py) obtains its 13 rows from
the earlier `current` reports. It uses the same reference executable across
workloads and checks each metric separately. All six-pair runs and the longer
24-pair run include cold starts and the entire timing distribution. The longer
run alternates which executable starts first twelve times each per workload.
Each executable provided 96 cold starts and 96 shutdowns per suite, plus 192
visual plans with four choices each in Decision.

| Trial | Original 13 passed in pair | Passed against historical values | Higher Drive / 165 | Higher Handoff / 157 | Higher Decision / 209 |
| --- | ---: | ---: | ---: | ---: | ---: |
| Initial standalone | 11 | 6 | 2 | 4 | 0 |
| Before changes, updated sampler | 7 | 0 | 3 | 3 | 5 |
| First implementation | 10 | 5 | 6 | 2 | 1 |
| Compact | 12 | 2 | 6 | 2 | 0 |
| Alternative event decoder, discarded | 10 | 1 | 3 | 11 | 1 |
| Compact repeat | 11 | 4 | 9 | 3 | 1 |
| [Compact, 24 pairs](../qa/latency/extended-targets.csv) | 13 | 3 | 1 | 1 | 0 |
| Deferred profile lookup, discarded | 7 | 4 | 8 | 3 | 4 |

The two [remaining increases](../qa/latency/extended-higher.csv) in the longer
run were Drive close p95 (5.9138 to 17.0201 ms) and first Handoff call p95
(1.6253 to 1.6860 ms). Five of 96 candidate Drive exits took at least 17 ms.
A shorter [repeat](../qa/latency/verify-higher.csv) also recorded six higher
maximum read counters, each by 444 bytes. No cause was established.

| Decision, 24 pairs | Combined | Compact |
| --- | ---: | ---: |
| Startup median, ms | 68.446 | 38.992 |
| First call p95, ms | 1.802 | 1.771 |
| External status plan p95, ms | 9.480 | 8.648 |
| Visual plan median / p95, ms | 9.438 / 11.000 | 8.463 / 9.771 |
| Private memory median / max, MiB | 11.41 / 11.67 | 9.08 / 9.56 |
| Working set median, MiB | 50.83 | 40.49 |
| Accumulated CPU median / max, ms | 218.750 / 312.500 | 171.875 / 203.125 |

Resource figures cover four clients at the visual sample including prior work.
The separate six-pair [old standalone](../qa/latency/verify-direct-decision-paired-prior.json)
and [compact](../qa/latency/verify-direct-decision-paired-native.json) comparison had
74 higher Drive, 54 higher Handoff and 82 higher Decision metrics.
Visual median private memory rose from 8.975 to 9.107 MiB and CPU from 148.438
to 171.875 ms. Against the older partial 7f095c30 preview, Drive first call median
rose from 1.224 to 1.249 ms. All other shared metrics passed in that comparison.
The [five-trial Decision](../qa/latency/verify-decision.json), [Drive](../qa/latency/verify-drive.json)
and [Handoff](../qa/latency/verify-handoff.json) reports for the selected launcher
passed all 531 checks against **each** archived Python reference. The discarded
deferred lookup trial increased external plan p95 to 12.943 ms against 12.165
and 12.622 ms on Python.

### Sustained operation

The [session diagnostic](../qa/profile_mcp_session.py) keeps four clients open and
runs 128 tasks through one. It measures the client up to the first fake-app
request, the exchange until the final scripted reply, and the return to the client.
It also measures time to stdout EOF separately from subsequent process exit.
In the [compact Drive repeat](../qa/latency/session-verify-after.json), the visual
plan median was 8.599 ms. The exchange spanned 7.762 ms at the median and includes
multiple client, server and scripted app operations. This does not isolate model
or network latency. Shutdown medians were 3.433 ms to EOF and 0.874 ms thereafter.
Four exits cannot establish the cause of the long tail in the paired runs.

Post-stop private memory reached 9.082 MiB at task 48 in that Drive run and
7.082 MiB at task 24 in [Handoff](../qa/latency/session-verify-handoff-after.json).
Each remained at that level in subsequent eight-task samples through task 128.
Both ended with 566 handles and 28 threads before disconnect and zero surviving
processes afterward. This bounds the observation to those runs. Desktop and GPU
behavior, live providers, installer size, upgrade and rollback remain unverified.

## Connection and shutdown

The [Windows measurements](../qa/response/README.md) cover the standalone launcher
at `63cec0af` with optimization level `s` and eight code generation units.
Its size fell by 24 KiB, from 2,988,032 to 2,963,456 bytes. The desktop profile
and the default Python entry point are unchanged. The comparison uses synthetic
tasks and an authenticated local stub. Each release build and test runs under
a 10% CPU hard cap and a 1,920 MiB aggregate commit limit in a separate Windows
job. Jobs run one at a time.

The new EOF test first failed with a reader still holding the dispatcher.
The server now retires its link before waking the waiter on EOF or a dispatch
error. It also closes the link on timeout handling failure. The connector
reads fresh credentials on every connection. Small frames can be dispatched
directly from the read buffer. Fragmented and oversized messages follow the
same size and deadline rules. The window and image size checks have dedicated
parsers with tests against the previous expressions. The build extracts public
variable names from the provider catalogue. The standalone MSVC build defers
loading Windows shell libraries until needed.

### Paired measurements

The [matched samples](../qa/response/metrics.csv) alternate `fa2dfdc2` and
the selected build 24 times per workload. Each pair uses four clients per
side. The first status includes a new connection and authentication. The
timings below use 96 calls per side for the first status and close, and
192 calls per side for starting a Handoff task. No samples were trimmed.

| Operation | Previous median / p95 ms | Candidate median / p95 ms |
| --- | ---: | ---: |
| Drive close | 4.557 / 25.395 | 2.919 / 5.471 |
| Drive first status | 1.2665 / 1.767 | 1.229 / 2.135 |
| Handoff first status | 1.250 / 1.768 | 1.234 / 1.930 |
| Handoff start | 0.538 / 0.999 | 0.503 / 1.016 |
| Handoff close | 4.251 / 5.666 | 2.936 / 5.274 |

| Four clients, medians | Previous private MiB | Candidate private MiB | Previous CPU ms | Candidate CPU ms |
| --- | ---: | ---: | ---: | ---: |
| Active Drive | 8.037 | 5.443 | 78.125 | 62.500 |
| Active Handoff | 7.057 | 4.645 | 78.125 | 46.875 |
| Visual choice | 9.102 | 6.525 | 187.500 | 156.250 |

The candidate passed 528 of 531 comparisons against the previous compact
launcher, including all 200 CPU and memory comparisons. CPU time is cumulative
across the sampled processes. The resource count includes private bytes,
working set, sums of process peak working sets and peak commit, and CPU time.
The [three increases](../qa/response/increases.csv) in the `matched` trial are
the first status p95 for both modes and Handoff task start p95. The visual
workflow p95 fell from 19.175 to 14.949 ms with a simulated provider.
The shorter six-pair `size` trial recorded 25 increases, including five
CPU measurements. It is preserved separately.

### Earlier integrated preview

A second 24-pair run used the same integrated preview as the [original 13
targets](../qa/response/targets.csv), `d476a606`. Drive close p95 fell from
19.183 to 5.240 ms. Handoff first status p95 fell from 2.102 to 1.628 ms.
These results differ from the previous compact comparison. All 200 CPU and
memory values were equal or lower. Four of 531 measures increased.

| Operation | Integrated ms | Candidate ms |
| --- | ---: | ---: |
| Drive finish p95 | 0.7882 | 0.8183 |
| Handoff start median | 0.5324 | 0.5401 |
| Handoff stop p95 | 0.7470 | 0.7487 |
| Decision close p95 | 15.1337 | 22.5650 |

Of the original 13 timings, 11 passed against the integrated executable in
that run. Handoff stop and Decision close missed their p95 targets. None of
the 13 passed against the archived integrated numbers. The same reference
binary also ran slower than its historical values in all 13 cases. These
historical numbers are separate from both Python references.

### Other comparisons and limits

* In six pairs against the [earlier standalone launcher](../qa/response/direct-drive-paired-prior.json)
  at `4bd9c151`, none of the 200 CPU and memory values increased. Eleven timings
  increased, including Drive close p95 from 14.541 to 20.431 ms. Handoff first
  status p95 fell from 1.648 to 1.387 ms. The visual task used 8.97 versus 6.53
  MiB of private memory and 187.5 versus 125.0 ms of CPU time at the median.
* Five trials against the two archived Python references passed all 531 measures
  for each reference. Compared with [the more recent Python run](../qa/decision/),
  Drive close p95 fell from 135.873 to 14.699 ms and Handoff first status p95
  from 4.420 to 1.890 ms. These references were recorded on different runs.
* [One-client discovery](../qa/response/discovery.json) compares 24 pairs for
  each path mode. With explicit paths, median startup fell from 39.576 to
  34.784 ms and median private memory from 1.72 to 1.12 MiB. Maximum bytes read
  rose from 267 to 6,295. With default Windows folder resolution, median startup
  rose from 39.516 to 40.518 ms, p95 fell from 44.269 to 43.397 ms, and peak
  private memory grew by 4 KiB. The client issued no tool call. The normal
  workload uses explicit paths for isolation. Its resource savings cannot be
  assumed for live clients with default profile paths.
* In the separate 128-task sessions, four clients stayed open. After stop,
  [Drive](../qa/response/session-drive-after.json) held 6,860,800 private bytes
  at every sample from task 8 through 128. [Handoff](../qa/response/session-handoff-after.json)
  held 4,898,816 bytes throughout. At task 128 the previous compact launcher
  used 9,723,904 and 7,389,184 bytes respectively. Handles fell from 566 to
  302 for both. Threads fell from 28 to 24 and 25 respectively. Both runs
  ended with zero surviving processes. Across those four Drive shutdowns the
  median time to stdout EOF fell from 3.185 to 1.845 ms. The median time from
  EOF to process completion fell from 0.793 to 0.570 ms. These observations
  do not rule out leaks in longer sessions or in the desktop app.

The first experiments overlapped heavy host activity. The raw reports include
outliers and failed comparisons. Windows CPU accounting has coarse steps and
the pipe timings include scheduling. The measurements cannot isolate the cause
of every difference. Do not switch the default or remove the Python server.
Live input, real models, GPU use, packaging, upgrade and rollback remain untested.

## Measuring MCP connections

The [new profiler](../qa/profile_mcp_calls.py) runs two standalone Windows
builds with an isolated fake app for each. With the Python environment ready,
run this in PowerShell with two reviewed local executables.

```powershell
bridge\.venv\Scripts\python.exe scripts/test_windows.py calls --prior build\previous.exe --candidate src-tauri\target\release\vayun-mcp.exe
```

Use this for routine diagnostics. It does not compile anything and it is
separate from `all`. The guard applies the same CPU and memory limits as
other suites. There are ten launches total, one Drive and four Handoff
clients per build. Wait at least 30 seconds after completing initialization
before launching the next process, including across suites. This limits how
often new executables can trigger scanner work outside the Windows job.

Each client completes real MCP initialization over pipes. The first status
must authenticate with a synthetic app. Each subsequent reconnect closes the
old socket, waits for the disconnect to reach the reader, then times a new
status request. A successful sample requires one new login, one new client
and a valid response. The client never retries. The two binaries alternate
order for 96 reconnects in each mode. Four Handoff clients stay connected
for 24 batches of eight detached dry tasks. Every batch includes 250 ms
idle and 30 status calls before the first start. Each task requires an
acceptance from the app and a verified stop. The benchmark records the
first and later starts separately as well as the full set of 192 starts.
It checks for remaining processes after closing all pipes.

Startup includes process creation and discovery. First status and reconnect
each include the request, connection, authentication and reply. The interval
to the app accepting a socket includes local scheduling and client work.
The interval from a task arriving until the final reply is sent includes
broadcasting progress to the four clients. Network transport here is local.
The first status comes from only one or four fresh processes per mode.
Report those observations separately. Never substitute pooled reconnects for
fresh launches in the [original 24-pair check](#connection-and-shutdown).

### Windows trial on 26 December 2026

The candidate at `eba11b36` borrows the token during login and the fields
of short thinking and stopped notifications. The complete frame parser still
handles other messages. It rejects duplicate names in the greeting. A pending
timer wake is recorded under the lock. The server rechecks redaction if NFC
composition changed the text. Both the duplicate greeting and redaction tests
failed on the preceding source before the fixes.

**Retain the existing Python MCP command.** In the two initial six-pair
comparisons with the same reference (`fa2dfdc2`), the previous launcher
missed all three paired targets and the candidate missed two. The candidate
missed all three historical values and had 61 increases out of 531 paired
measures. Both the host load and process startup times varied sharply.
The user reported multiple simultaneous antivirus scans during repeated
launches. The process creation measurement includes operating system work
and cannot assign time to a particular scanner. The Windows job limits cover
the test process tree. Separate system services are outside the job.

| Fresh processes, p95 in ms | Original target | Pre-change / its reference | Candidate / its reference |
| --- | ---: | ---: | ---: |
| First Drive status | 1.7667 | 1.8775 / 1.8295 | 6.7267 / 3.9770 |
| First Handoff status | 1.7679 | 1.7207 / 1.4669 | 4.1706 / 2.8683 |
| Start a Handoff task | 0.9991 | 1.0079 / 0.9324 | 1.2695 / 2.1448 |

The following [paced run](../qa/calls/resident.json) compares the previous
launcher directly with the candidate. It used 74.9 MiB of peak job commit
and left no processes running. Median creation time alone for the four
Handoff clients rose from 29.168 to 388.396 ms. The single Drive spawn
took 283.526 ms before and 6,848.973 ms after. Subsequent discovery took
10.058 and 11.085 ms. These small samples do not establish startup p95.

| Existing processes, ms | Samples per version | Previous median / p95 | Candidate median / p95 |
| --- | ---: | ---: | ---: |
| Drive reconnect | 96 | 1.4832 / 2.1215 | 1.5188 / 3.0528 |
| Handoff reconnect | 96 | 1.0918 / 1.7161 | 1.0594 / 1.8242 |
| First start in each batch | 24 | 0.6573 / 0.9818 | 0.6561 / 0.9312 |
| All Handoff starts | 192 | 0.4956 / 0.7369 | 0.4869 / 0.7667 |

After 192 tasks the four Handoff clients used 4,689,920 versus 4,644,864
private bytes and 93.750 versus 78.125 ms of cumulative CPU time. One Drive
client after 96 reconnects used 1,155,072 versus 1,224,704 private bytes
and 78.125 versus 187.500 ms of CPU time. The [archive](../qa/calls/README.md)
retains both measured workloads, including unfavorable results. No additional
24-pair launch run was performed after the overlapping scans were reported.

## MCP timings inside Rust

The [paired profile](../qa/profiler/README.md) compares the same release
settings and timing hooks on both sides. It uses the process creation
limits described above. The shortest of nine measured gaps was 30.003 s
after initialization. Process creation and discovery, the first authenticated
call, reconnecting from an existing process and ordinary calls on the same
socket are separate samples. A reconnect is never counted as a launch.

| Cold start, ms | n per build | Before | After |
| --- | ---: | ---: | ---: |
| Drive launch and discovery | 1 | 400.5221 | 393.0808 |
| Drive first status | 1 | 1.2644 | 1.2796 |
| Handoff launch and discovery, median | 4 | 393.5611 | 384.4679 |
| Handoff first status, median | 4 | 1.3289 | 1.3120 |
| Handoff first status, maximum | 4 | 1.8565 | 1.4461 |

| Existing process, ms | n per build | Before median / p95 | After median / p95 |
| --- | ---: | ---: | ---: |
| Drive reconnect | 96 | 1.4881 / 2.1230 | 1.4733 / 1.9297 |
| Handoff reconnect | 96 | 0.9751 / 1.6935 | 1.0089 / 1.7583 |
| Drive warm status | 720 | 0.0835 / 0.1464 | 0.0866 / 0.1674 |
| Handoff warm status | 720 | 0.0862 / 0.1610 | 0.0869 / 0.1634 |
| First Handoff start in each batch | 24 | 0.6378 / 0.9336 | 0.6248 / 0.8062 |
| All Handoff starts | 192 | 0.4773 / 0.7381 | 0.4801 / 0.7004 |

All observed candidate first calls and the task start p95 in this profile
were below the historical thresholds of 1.7667, 1.7679 and 0.9991 ms.
The Drive first call increased by 0.0152 ms against the paired baseline.
The limits remain unchanged. One and four launches cannot establish
fresh-process p95 or justify switching the installed MCP server.

After 24 batches, cumulative Drive CPU fell from 265.625 to 234.375 ms.
Drive private memory increased from 1,176 to 1,224 KiB and its working set
increased from 6,200 to 6,256 KiB. Across four Handoff clients CPU fell
from 93.750 to 78.125 ms and private memory fell from 4,724 to 4,664 KiB.
Their summed peak commit increased from 4,900 to 4,904 KiB. Private memory
held steady at the initial value at every measured checkpoint on each side.
No client remained after cleanup. These results do not establish an
across-the-board resource improvement.

Rust now reads the credential file into a bounded buffer on each connection,
recognizes the exact greeting directly, and handles short acceptances without
building an intermediate JSON object. Atypical frames retain duplicate-field
checks. In the paired profile, greeting validation p95 fell from 5.5 to
0.3 µs on Drive reconnects. TCP connect alone took 818 µs at p95. The larger
delays are outside greeting parsing. The hub sends complete lines with
vectored writes and enables TCP_NODELAY after authentication. A separate
Rust loopback test measured p95 of 744 to 711 µs over 96 logins and
201 to 151 µs over 192 dry task exchanges. The paired profile uses a
synthetic Python app, so it cannot measure this hub change.

The [unprofiled sample](../qa/profiler/release.json) ran one complete
trial of each original scenario. Drive first status ranged from 1.0667
to 1.5136 ms. Handoff first status ranged from 1.3457 to 1.8724 ms.
One of four Handoff first calls and one of eight task starts (1.0150 ms)
exceeded the historical p95 limits. The [target comparison](../qa/profiler/targets.csv)
keeps the single-trial maxima separate from the 24-round reference. Keep
the installed command unchanged until the release comparison passes.

## Colour search

The measured change is in [colour search](../bridge/openskydive_bridge/color_block.py).
The bridge now grows each candidate once per search. It checks the colour before looking
through previous boxes and uses the same median, size, spread and text rules as a point check.
A scan can discard a failed seed immediately. A direct point check still distinguishes a block
cut off by the area from a block that is too large. Each search starts with fresh pixels and text.

These measurements use generated images, trees and a fake display. They exclude real screen
capture, input, model calls, human response time and billing. The default Confirm All policy
continues to disallow a single approval for repeated clicks.

## Drive input checks

Run `bridge/.venv/Scripts/python.exe -I -B qa/bench_drive_inputs.py` and repeat with
`--bridge <previous-checkout>/bridge` for the baseline. The test desk records each command without
executing it. Prompts are disabled in the simulation to isolate the input checks. Each task has a
movement, a click and an edit that should run, plus three unintended actions. The script checks that
the intended actions ran and reports how many unintended ones reached the desk.

| 50 simulated tasks per version on Windows | Before (`1cb79d27`) | With Drive checks |
| --- | ---: | ---: |
| Click after moving without checking the screen | 50 | 0 |
| Repeat click without another observation | 50 | 0 |
| Repeat typing without another observation | 50 | 0 |
| Median time per intended action | 1.935 ms | 2.267 ms |

The extra 0.332 ms in this sample includes Python dispatch and scheduling. It is a local measurement
with other test suites running. It says nothing about a website's bot score or end-to-end latency.

## Reproduce on Windows

Run from the repository root with the bridge development dependencies installed. Each script
checks its results before reporting timings. Use a normal Python interpreter with assertions on.

```powershell
$py = 'bridge/.venv/Scripts/python.exe'
& $py qa/bench_color_block.py
& $py qa/bench_element_labels.py
& $py qa/bench_safety.py
& $py qa/bench_plan.py
& $py -m pytest -q bridge/tests/test_color_block.py bridge/tests/test_color_block_spans.py bridge/tests/test_element_labels.py bridge/tests/test_element_labels_scan.py bridge/tests/test_plan_runner.py bridge/tests/test_desktop_policy.py
```

## Results

Windows 11 x64, CPython 3.12.16, Pillow 13.0.0. Each entry is the median of seven
rounds in milliseconds, alternating which implementation runs first. Development builds
were running on this machine. Compare the paired measurements within a row. Absolute
timings can vary considerably with load.

| Operation | Reference | Before (ms) | After (ms) | Speedup |
| --- | --- | ---: | ---: | ---: |
| Grow a 16 × 16 square | openSkydive v0.3.0 | 2.281 | 0.931 | 2.45× |
| Grow a 32 × 32 square | openSkydive v0.3.0 | 6.756 | 0.829 | 8.15× |
| Grow a 64 × 64 square | openSkydive v0.3.0 | 36.347 | 1.674 | 21.71× |
| Read 100 labels | Always scan menus | 2.001 | 0.968 | 2.07× |
| Read 1,000 labels | Always scan menus | 27.522 | 18.802 | 1.46× |
| Read 5,000 labels | Always scan menus | 193.348 | 64.578 | 2.99× |
| Scan one eligible block | 627c399 | 1.929 | 1.245 | 1.55× |
| Reject 15 blocks with text, find one | 627c399 | 33.607 | 12.833 | 2.62× |
| Reject 15 isolated pixels, find one | 627c399 | 11.533 | 4.809 | 2.40× |
| Scan two eligible blocks | 627c399 | 2.545 | 1.672 | 1.52× |

- The first six rows recheck earlier work. The reference flood fill is from openSkydive
  v0.3.0 (`b4c3dcc4`). It gave the same block statistics and refusal codes on 5,000 seeded
  RGB and RGBA cases. The label benchmark forces the old second pass on warm reads while
  keeping the current gate on both sides. The tables match, including reuse of a menu item
  number and retention of a Thai transfer warning.
- The last four rows compare full 128 × 128 scans with the search loop from `627c399`,
  both using the current point checks. All 128 extra seeded area scans gave the same
  ordered candidates. Unit tests also check ambiguous targets, clipped edges, misleading
  colours, text, size, uneven fills, all RGB thresholds and changes between frames.

## Cold privacy and safety checks

Two checks were sensitive to concurrent builds. The [name scrubber](../bridge/openskydive_bridge/watch_area.py)
used to try thousands of possible names at each word boundary. It now checks the possible
initials there using the same Unicode case rules before trying the full names. For an ASCII
label the [gate](../bridge/openskydive_bridge/gate.py) can rule out patterns requiring Thai,
Chinese, Japanese or Korean characters immediately. Prices and word checks still apply.

The [safety benchmark](../qa/bench_safety.py) clears the expression and verdict caches before
each of five rounds. Run the same script against the reviewed `65952b43` bridge and the
current bridge. Compare the printed SHA-256 of the complete synthetic results. All six
pairs matched here, including the order and contents of the label tables.

| Workload | 65952b43 median (ms) | Updated median (ms) |
| --- | ---: | ---: |
| Status with 3,000 user folders | 983.26 | 41.29 |
| Same, with a name repeated in uppercase and beside Thai text | 1,004.43 | 126.05 |
| Area diagnostic with 3,000 user folders | 989.50 | 46.84 |
| Same, with the repeated name | 993.40 | 138.65 |
| 6,000 long ASCII labels | 468.16 | 364.04 |
| 6,000 short labels with eight distinct captions in several scripts | 51.91 | 76.31 |

The mixed-label timing varied under load. A separate nine-round comparison alternating
the old and new gate checks measured 48.35 and 45.31 ms for the mixed tree and 527.60 and
350.88 ms for ASCII. The mixed workload shows no reliable speedup. The cold-read test for
34,000 distinct labels exceeded two seconds twice during earlier builds. Its latest run
after the change took 1.17 s. The existing timing limits remain in place.

### ASCII label filtering

The 6,000-label check still crossed its 500 ms budget during a concurrent build. For
an ASCII label, the filter now splits words into runs of A–Z and a–z. It checks those
words with the same multilingual rules. Only a dollar sign or one of the currency codes
can start or end an ASCII price, so other ASCII labels can skip the price expression.
The expression itself is unchanged. Labels containing any non-ASCII characters use the
general filter, including the checks for Thai payments and transfers.

Seven cold rounds of the same two label workloads, alternating the filter from
`8b126805` and the updated filter in one Python process, gave medians of **397.27
and 113.85 ms** for ASCII (3.49×). The earlier filter reached 571.60 ms and the
updated filter peaked at 132.89 ms. The mixed tree measured 81.03 and 70.39 ms.
Mixed timings varied enough between runs to rule out a reliable speedup claim.
All three ordered tables matched after every read. The filters agreed on 5,000 seeded
ASCII cases including currency codes, punctuation and risky words. The
[regression tests](../bridge/tests/test_ascii_labels.py) also cover every currency code
in both positions and the distinction between a listed price and a button.

## Checked batching

[The plan benchmark](../qa/bench_plan.py) compares four single-step `run_plan` calls with one
four-step call. Both use the existing [PlanRun](../bridge/openskydive_bridge/plan_runner.py)
and [Gate](../bridge/openskydive_bridge/gate.py). A simulated display accepts exactly the next
expected key after a simulated approval. Each step requires a new `tree_text` result.

| Strategy | Tool calls | Reads including window listings | Approval requests | Argument and reply bytes | Median ms |
| --- | ---: | ---: | ---: | ---: | ---: |
| One call per step | 4 | 12 | 4 | 1,293 | 2.076 |
| One plan | 1 | 6 | 4 | 789 | 1.807 |

Both produced `1234` and stopped at step two on Skip, a failed check or a refused
`โอนเงิน` button with the neutral title “Next”. The fake clock keeps the timing fields
in the replies fixed. An external timer measures the runner. The byte count covers compact
UTF-8 JSON arguments and the text returned by the tool. It excludes the rest of a model
request. Actual model turns, billed tokens and cost remain unmeasured.

## Choosing an execution path

Use this order when designing a task. Each route needs separate permission. Missing
permission, a refusal or an uncertain result should end the step. Never try the same
operation through a more powerful route to get around a refusal.

| Preference | Current support and next validation |
| --- | --- |
| 1. Direct API or MCP | Prefer a scoped, typed operation with a verifiable result. [MCP](mcp.md) currently lets an external caller drive Vayun or hand off a task. It is off by default. An outbound application API adapter would be new work. |
| 2. Browser DOM or Playwright | A future adapter for authorized pages should constrain the origin, frame, action and redirect chain. Treat page text as data. Test on synthetic pages in a separate browser profile before considering a real task. |
| 3. Native accessibility | Use the existing tree and element identifiers when they name the target uniquely. Let a planner propose predictable steps in one app, up to [12 per plan](../bridge/openskydive_bridge/plan_steps.py). Require an explicit check for every state change. Stop at an unpredictable transition. |
| 4. Local vision | [GUI-Actor-2B](local-model.md) can propose a point when the tree is insufficient. Confirm it against fresh window information. The [PyTorch backend](../bridge/openskydive_bridge/locate_torch.py) budgets about 5.95 GB of free memory at 16 bits. Validate free VRAM, cold load, warm latency, missing targets and false matches before considering preload. No weights were downloaded for this test. |
| 5. Cloud vision | Require permission to send the particular content to that provider. Minimize the visible data first. The [screenshot budget](../bridge/openskydive_bridge/screenshot_budget.py) limits some payloads through compression. Compression does not hide secrets. |

For tasks restricted to visible desktop interaction, exclude API, MCP, DOM and accessibility
inspection unless that operation is expressly permitted.

On Windows the [region stream](../src-tauri/src/desktop_driver/stream/) uses
Windows.Graphics.Capture. It can include covering windows. Measure frame age,
scale and occlusion in an isolated test desktop before enabling a capture experiment.
An old observation or a cached approval must never authorize input. Keep reusable parsing
work separate from current window identity, focus, driver session and the target under the
pointer. Re-read after a pause, driver reset or unexpected change.

For a future authorized end-to-end comparison, replay the same synthetic tasks and report
median and p95 time, correct completions, wrong targets, missed approvals, stop latency,
model calls, input and output tokens, cached tokens and actual charges separately. Reject a
faster variant if any safety check regresses.
