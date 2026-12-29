# Windows Phase 1 measurements

To compare the original and the end build of a phase, follow [phase-bench.md](phase-bench.md). What round 23
made faster and smaller, and what is still to confirm on Windows, is in [optimize-23.md](optimize-23.md).

The other pages are records of their day. Some scripts that they name drove the packaged Python worker, the C# driver or
the two DLLs for that worker. Those are not in the checkout any more, and neither is the Python side (`--reference`,
`--python`) of the benchmarks that remain. `f737a83` is the last commit that has them. The two files that packed the C#
driver are last in `1914c1e5`.

See [the desktop driver in Rust](rust-driver.md), [visible pixels only](visible-pixels.md),
[foreground Drive with a saved early speech setting](quiet-drive.md),
[hourly voice spending](voice-budget.md),
[the standalone Windows speech libraries](speech-layout.md),
[checked waits](bar-wait.md), [checked plans on the Windows bar](bar-plan.md),
[speaking during a reply](voice-playback.md),
[spoken commands and number confirmation](voice-policy.md),
[local speech processing](speech.md),
[text-only local Dry run](dry-plan.md),
[the standalone Windows driver](driver-split.md),
[Rust target and area checks](region-checks.md),
[packaged Rust pixel comparisons](vision-library.md),
[local visual Handoff, input verification and app notes](visual-handoff.md),
[silent Demo with saved preferences](saved-demo.md),
[selective Demo Drive and manual review](selective-drive.md),
the [sensitive action checks](commitment.md),
the [app notes comparison](notes.md),
the [local instruction changes and speech setup](local-changes.md),
the [101-module package and Desktop checks](iris-package.md), the
[Thai follow-up experiment](reply-language.md), the
[offline Windows diagnostic comparison](diagnostics.md), the
[local follow-up comparison](follow-up.md), the
[one-app refusal check](private-drive.md), the
[local visual request comparison](visual-agent.md) and the
[earlier 104-module package](visual-package.md) for the
latest Windows checks. These experiments leave the installed app unchanged.

The installed reference was built from `07b38d43`. The experiments use a
staged copy of that interpreter and a release library test binary built with
`src-tauri/native-release.toml`. They cover individual workers, not a clean
VM or the complete release gate. No test used a personal window, microphone,
real model request or actual pointer or keyboard action.

[jobs.csv](jobs.csv) includes the update, compilation and test jobs. The
Windows job object capped each process tree at 10% CPU and 1,920 MiB of
committed memory with below-normal priority. Jobs ran serially with one
Cargo worker. Manual samples used separate launches with over 30 seconds
between invocations of the same benchmark executable. A cold sample starts
a process without clearing OS caches. The Rust test harness is part of that
cost. Warm samples stay inside the same process. These small samples show
direction, not statistically established production latency.

For later rounds see [Demo Drive and Windows packaging](drive.md)
and [the direct picker decoder, unpacked sizes and desktop timings](picker.md).

## Scripted overlay

Run `qa/bench_ui_demo.py --python` and, separately,
`qa/bench_ui_demo.py --rust PATH` under the Windows test guard. PATH is the
release test executable from `cargo test --release --locked --lib --no-run`
with the Windows release overrides. The script requires the same four step
titles and step numbers, two prompts with matching questions and buttons,
and identical completion text. It checks the process tree at task boundaries
and after close. Each run completes one cold and two warm tasks.

| Metric | [Python](demo-before.json) | [First Rust](demo-after.json) | [Adjusted Rust](demo-candidate.json) |
| --- | ---: | ---: | ---: |
| Cold first event, ms | 511.065 | 55.260 | 38.470 |
| Warm first event median, ms | 3.820 | 0.283 | 0.289 |
| Warm completion median, ms | 3988.81 | 4022.95 | 3957.51 |
| Close, ms | 45.40 | 5.03 | 5.55 |
| Cumulative CPU through last task, ms | 484.375 | 62.500 | 46.875 |
| Private bytes at last task | 29020160 | 3796992 | 3485696 |
| Sum of peak commit bytes | 37257216 | 3817472 | 3833856 |
| Threads at last task | 8 | 9 | 9 |
| Handles at last task | 268 | 232 | 232 |
| Bytes written | 2667 | 3553 | 3553 |

The initial Rust worker spent longer showing the four simulated steps. The
adjusted version gives each demo step 984 ms before the next render turn.
This is a deliberate change to presentation timing. The completion time
includes that change. Only the first-response measurement precedes the
delays. The hosted Rust test uses one more thread and writes more bytes
including test framing. These remain open comparisons. No driver was
started and neither worker left a process running.

## Private app chooser

Run `qa/bench_picker.py --python` and `qa/bench_picker.py --rust PATH`
separately. Both read the same generated 192-entry catalogue and must
return the same 63 names, preserving order. The Python worker imports
the packaged name filter. Rust parses a protocol directory with duplicate
key checks. No real driver enumeration is performed. Each run performs
one first parse and 31 timed warm parses. The original measurement refused
the Windows console host. The corrected check includes that host's resource
counters and still rejects unexpected processes.

| Metric | [Python](picker-before.json) | [First Rust](picker-after.json) | [Instrumented Rust](picker-candidate.json) |
| --- | ---: | ---: | ---: |
| Launch through first result, ms | 148.892 | 1272.152 | 1562.623 |
| First parse and filter, ms | 0.772 | 0.389 | 0.433 |
| Warm median, ms | 0.310 | 0.279 | 0.261 |
| Warm p95, ms | 1.559 | 0.385 | 0.344 |
| Cumulative CPU, ms | 109.375 | 78.125 | 62.500 |
| Final private bytes | 9547776 | 3899392 | 3801088 |
| Final threads | 7 | 8 | 8 |
| Final handles | 188 | 238 | 232 |

The newly compiled executable took longer to start in both Rust runs.
The last run separately timed the **already loaded test worker**, as
the Rust chooser lives in the desktop process. Its first request took
0.704 ms after readiness. The sample excludes the time spent collecting
the idle counters. The worker went from 232 handles and eight threads at
idle to the same counts after 32 catalogues. This is an offline fixture.
Opening Settings, launching the C# driver and reading a real catalogue
remain unmeasured. The extra cold time has no established cause.

## Setup checks

The staged voice-status comparison used an empty temporary profile. The
missing byte count and problem matched. Python needed 165.372 ms and Rust
0.401 ms on the first check. Thirty warm Rust checks had a median of
0.212 ms and p95 of 0.298 ms. No download took place.

The Rust package diagnostic checked manifests and hashes in 10.256 ms on
the first run and 3.872 ms at the median of eleven warm runs. The full
Python probe including imports took 8486.291 ms. These checks have
different coverage. The native result explicitly warns that it cannot
confirm imports. The full diagnostic remains the default.

## Matched host measurements

Run each script once with `--reference PATH` and once with `--rust PATH`.
The four processes used the identical release test host
`add7371ba8cc947979db854697b07536bceb61e68b8bb341bcb560ffcc853c7a`.
The reference host starts the staged Python child. The native worker runs
inside the host. Totals include the console hosts. Each sample starts a
new process, with no deliberate cache eviction. The order was Rust picker,
reference Demo, reference picker, Rust Demo. Startup to READY includes
libtest and precedes task admission. Picker times exclude the sampler
pause after READY. CPU is cumulative through the last result, not CPU
percentage. Small deltas can be below the Windows accounting tick.

| Metric | [Demo reference](paired-demo-reference.json) | [Demo Rust](paired-demo-rust.json) | [Picker reference](paired-picker-reference.json) | [Picker Rust](paired-picker-rust.json) |
| --- | ---: | ---: | ---: | ---: |
| Launch to READY, ms | 34.939 | 41.625 | 44.145 | 1485.135 |
| Launch through first result, ms | 524.322 | 42.223 | 117.616 | 1485.794 |
| Request through first result, ms | 489.380 | 0.595 | 73.471 | 0.660 |
| First parse and filter only, ms | — | — | 0.261 | 0.395 |
| Warm median first response or parse, ms | 9.837 | 0.278 | 0.288 | 0.258 |
| Warm parse p95, ms | — | — | 0.846 | 0.385 |
| Warm task completion median, ms | 3993.225 | 3949.219 | — | — |
| Close, ms | 12.881 | 5.263 | — | — |
| Total CPU, ms | 640.625 | 46.875 | 109.375 | 46.875 |
| Final private bytes | 32612352 | 3477504 | 13004800 | 3784704 |
| Final working set, bytes | 64806912 | 19931136 | 40681472 | 19189760 |
| Sum of peak commit bytes | 40189952 | 3825664 | 13045760 | 3919872 |
| Processes / threads / handles | 4 / 17 / 511 | 2 / 9 / 232 | 4 / 15 / 430 | 2 / 8 / 232 |
| Bytes read / written | 4743429 / 6717 | 1431 / 3573 | 661645 / 30429 | 32405 / 2628 |

The first run of this host is the slowest before either implementation
sees the request. No scanner or other process was identified as the cause.
Both the launch-inclusive picker time and the first parse alone regressed
in this pair. An already running host sees a faster request, including
Python startup for the reference. The scripted Demo also uses the adjusted
presentation interval described above. Both variants passed the event and
cleanup checks. The pre-admission times, single cold pair and differences
in parse validation prevent a general no-regression conclusion.

## Checks on the Windows checkout

The suites from `scripts/test.sh` ran separately under the job guard. The
largest recorded process-tree commitment was 1,651.7 MiB. Four red rows are
retained. One is the rejected console-host sample described above. The
others reproduce history disclosure on a change of sharing or a follow-up
without a known predecessor. The corresponding final tests passed.

| Command or suite | Output |
| --- | --- |
| `npm.cmd run typecheck` and `npm.cmd run test -- --maxWorkers=1` | tsc exit 0, 31 files, 1,348 passed |
| `cargo test --locked --manifest-path src-tauri/Cargo.toml --lib --test mcp_mode --test update --test doctor --test voice_setup --no-fail-fast -- --test-threads=1` | 682 + 27 + 1 + 22 + 15 passed, 11 manual library cases ignored |
| `cargo clippy --locked --manifest-path src-tauri/Cargo.toml -- -D warnings` | exit 0 |
| Separate Cargo tests for `mcp_windows` and `closed_diagnostics` | 2 + 1 passed |
| Manually selected synthetic Windows OCR, visual plan and input settings tests | 2 + 1 passed |
| `python -B -m pytest -q -m 'not live' bridge/tests` | 5,858 passed, 204 skipped, 3 deselected, 3 expected failures, 2,792 warnings |
| `python -B -m unittest discover -s scripts/tests` | 229 run, OK, 39 skipped |
| `scripts/third_party_licenses.py` on staged Windows resources | 276 Rust, 2 npm, 112 Python |

The manual library tests include the isolated benchmarks and OCR above.
The separate Settings, frame and loopback timing loops were outside this
comparison. No real audio endpoint, Qwen replay, hosted model, live input,
real capture or asset download was requested. The portable package and
extra launcher stress matrix require separate builds or repeated launches.
Non-Windows builds, upgrade/downgrade in a clean VM, GPU sampling and
full installed-app performance remain outstanding. The release package
installed before this work does not contain these source changes.

## Outstanding evidence

The pilot predates the optional MCP Demo Drive routing patch. Neither
workload exercises that route, a real Private task or the
hosted planner. The separate executable, process tree, disk I/O and timing
differences above prevent a blanket pass. There is no paired clean-machine
record for the original frozen baseline, GPU, all retained resources,
live-device behavior or a Python-free installation. Phase 1 remains open.
