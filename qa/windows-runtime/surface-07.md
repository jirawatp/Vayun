# Local Agent editing and separation from MCP

The isolated Windows build adds a local Background editor. The app
installed on the workstation and the ordinary release cache remain
unchanged. The shipping installer still carries Python.

| Package | Source on `vayun/preview` | Desktop MCP sample | File inventory and Doctor |
|---|---|---|---|
| 06 | [48ae2f56](https://github.com/jirawatp/Vayun/commit/48ae2f56e637408e5c86216f7b32c5f31a5fcab3) | [Before](surface-06/mcp-06.json) | [Before](surface-06/doctor-native-runtime-06.json) |
| 07 | [091b5c37](https://github.com/jirawatp/Vayun/commit/091b5c3767b849569bc2e3566f5091b1360339f5) | [After](surface-07/mcp-07.json) | [After](surface-07/doctor-native-runtime-07.json) |

## What changed

- An explicit [local editor selection](../../docs/rust-migration.md#local-background-editor-on-windows)
  allows one proposed edit per task on the local Background bar. The
  MCP editor and gesture settings alone do not grant that capability.
- Captures record which of four profiles requested them. At approval
  and dispatch, check the app, profile, driver target and full window
  identity. A bar action requires its pinned window, while an MCP
  action cannot use that pin. OCR labels cannot authorize keyboard
  input. The bar cannot select an MCP label for any action.
- A local model can propose one bounded line of text or one editing
  key after an approved image. Each action has a local prompt. Reject
  proposals for another app, missing images, shortcuts and a second
  edit, even across pause or eviction of the earlier step from history.
  Verification needs another image approval. The next request omits
  the proposed value and the driver's receipt from recent steps.
  Images and the original goal can still reveal text.
- Offline tests exercise a simulated model and image, interrupted edits,
  origin mismatches, opt-in selection, approval refusal and missing
  evidence. They do not show that a real app retains background focus,
  accepts the message or produces the requested effect.

## MCP Drive

Use the [06 report](surface-06.md) for the baseline. The same fixed
simulated desktop workload uses one long-lived MCP process, 96
reconnects and 720 status queries in 24 batches. Each startup is a
single sample without flushing caches. The end of the final batch
provides memory, cumulative CPU, thread, handle and I/O figures.
No source of launch variance can be identified from these runs.

| Measurement | 06 | 07 |
|---|---:|---:|
| Create process, ms | 4536.1987 | 3313.646 |
| Launch through first response, ms | 4551.1175 | 3330.2378 |
| First response after discovery, ms | 2.0546 | 2.1906 |
| Reconnect median, ms | 1.36655 | 1.4616 |
| Reconnect p95, ms | 1.6152 | 2.3746 |
| Warm status median, ms | 0.0657 | 0.0766 |
| Warm status p95, ms | 0.1301 | 0.245 |
| Close, ms | 4.0508 | 4.1996 |
| cpu_ms | 171.875 | 125 |
| private | 2072576 | 2060288 |
| ws | 10711040 | 10645504 |
| peak_ws_sum | 10711040 | 10645504 |
| peak_commit_sum | 2072576 | 2060288 |
| read_bytes | 82337 | 82337 |
| write_bytes | 130507 | 130507 |
| threads | 7 | 7 |
| handles | 143 | 143 |
| Desktop executable, bytes | 14899200 | 14888960 |
| Staged package, bytes | 46214088 | 46203848 |

The launch through first response took 1,220.8797 ms less in 07.
Process creation accounted for nearly the entire difference. The first
response after discovery took 0.136 ms longer. Cumulative CPU fell by
46.875 ms, private memory by 12 KiB and working set by 64 KiB.
The package shrank by 10 KiB. No Python or console was observed with
the desktop MCP worker and no process remained after close.

Both median and p95 increased for reconnect and warm status.
The median status difference was 10.9 microseconds and p95 rose by
114.9 microseconds. Closing took 0.1488 ms longer. These results
miss the requirement for no regressions. Hold installation.

## Agent and Background

Both probes use a pipe with no console and one worker per trace.
The Agent sends four simulated inputs in a checked plan with three
simulated model calls. Background exercises refusal of 31 global
clicks. Each complete trace includes one cold operation and 30 warm
operations. Neither benchmark sends an edit to a live control.

**The Background baseline is 05.** The [06 runner](surface-06/bg-06-pipe.json)
stopped before the first operation. Use the last completed diagnostic
for comparison and keep its failure status. The Agent and desktop
baselines both use 06.

| Measurement | Before | 07 |
|---|---:|---:|
| Agent launch through first response, ms | 27780.3494 | 29575.1887 |
| Agent cold, ms | 5.9104 | 7.2779 |
| Agent warm median, ms | 0.34045 | 0.5818 |
| Agent warm p95, ms | 0.7432 | 1.8081 |
| Agent close, ms | 4.6768 | 6.3483 |
| Agent CPU, ms | 31.25 | 46.875 |
| Agent private bytes | 2985984 | 3125248 |
| Agent working set, bytes | 12480512 | 12689408 |
| Background launch through first denial, ms | 26048.9874 | 25995.9264 |
| First denial, ms | 0.2268 | 0.1443 |
| Warm denial median, ms | 0.09755 | 0.12355 |
| Warm denial p95, ms | 0.1416 | 0.2194 |
| Background close, ms | 324.2912 | 4.9711 |
| Background CPU, ms | 15.625 | 15.625 |
| Background private bytes | 1789952 | 1789952 |
| Background working set, bytes | 9719808 | 9748480 |

Both probes on 07 finished their fixed tasks. Both **failed** the
process count gate. The job total was four, the active count was
three at creation, two at readiness and one after shutdown. There
were two additional paired starts and exits after the worker start
packet. No active process limit or abnormal exit was recorded. No
worker survived. These measurements remain diagnostic only.

The 07 Background close of 4.9711 ms split into acknowledgement
(0.111 ms), stdout drain (3.5685 ms), process wait (1.2561 ms)
and final job accounting (0.0355 ms). These figures do not establish
why the earlier 05 close took longer.

Strict counting requires two total processes including the runner.
An extra process that exits before readiness still fails. The 07 QA
tool can keep diagnostic timings if the excess lifetime total is
stable, only two processes are active at readiness, and no termination
or later launch occurs. The [06 tool correction](surface-06.md)
has synthetic test coverage. Numeric job notification order cannot
identify a program or its parent.

- 06 test host `089e1d3f4ed05b739f999753ce0c4719d700edb283f48eda73068c8189a509dd`
- 07 test host `e5a552caefd36f4a6c2d0e87e99a1537fcf6815a8eb35e88e4633565ce71082d`
- [Agent 06](surface-06/agent-06-pipe.failed.json) and [Agent 07](surface-07/agent-07-pipe.failed.json)
- [Background 05](surface-05/bg-05-pipe.json) and [Background 07](surface-07/bg-07-pipe.json)

## Checks and resource limits

The [job log](surface-07/jobs.csv) records terminal states. Use one
Windows Job Object at a time with a 10% CPU hard cap and 1,920 MiB
aggregate commit limit. The worker probes have an additional 256 MiB
outer limit. Use one Cargo job and one test thread. Allow at least
37 seconds for cooldown and pressure checks between jobs.

Peak job commit was 1,842.2 MiB in the native library tests.
Performance tuning is deferred until after Python migration.

Cargo used `--offline --locked --manifest-path src-tauri/Cargo.toml`.
Release builds used the Windows Rust flags, native Tauri configuration
and `src-tauri/native-release.toml`. The cached release executable must
match its original hash before the staged MCP run.

| Command or check | Result |
|---|---|
| `cargo test --lib --features native-runtime -- --test-threads=1` | 1,026 passed, 22 ignored |
| `cargo test --lib -- --test-threads=1` | 985 passed, 27 ignored |
| `cargo clippy --tests -- -D warnings` with and without `native-runtime` | Both passed |
| `scripts/build-windows-native-runtime.ps1 -Name native-runtime-07 -UseReleaseCache` and `-AuditOnly` | Both audits found 17 files without Python |
| `python -B -m unittest scripts.tests.test_native_runtime scripts.tests.test_local_visual_bench scripts.tests.test_private_drive_bench` | 30 passed |
| `qa/check_native_runtime.py` with an empty Demo profile | Exit 0 with warnings for the local locator and cloud voice |
| `cargo test --release --lib --features native-runtime --no-run` | Compiled, job peak 1,767.8 MiB |

The full Release suite stayed off after the prior unexpected
[Windows restart](surface.md). Ignored tests include timing, driver,
OCR and audio cases. The complete `scripts/test.sh` matrix was not
run. Rust integration suites `mcp_mode`, `update` and `doctor` launch
many processes. Paced MCP and Doctor probes cover only a subset.
The unchanged overlay and compatibility bridge were outside this
run, including TypeScript checking, Vitest, bridge pytest and the
unrelated build-tool suites. No real desktop capture, input, voice,
model service, optional locator, GPU measurements, VM installation,
upgrade or rollback took place.
