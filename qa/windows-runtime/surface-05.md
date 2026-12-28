# Windows native Agent and directed pointer measurements

**Keep the installed version.** Warm status was faster. Cold start,
CPU time, reconnect p95, working set and package size regressed. A
single launch per build cannot separate application changes from cache,
scanner or machine activity. Do not treat these as repeated cold runs.

| Package | Source on `vayun/preview` | Desktop MCP sample | File inventory and Doctor |
|---|---|---|---|
| 04 | [0cc2a860](https://github.com/jirawatp/Vayun/commit/0cc2a86065a5a90ef330beaf60a64f7036cb60e5) | [Before](surface-04/mcp-04.json) | [Before](surface-04/doctor-native-runtime-04.json) |
| 05 | [aad0ec35](https://github.com/jirawatp/Vayun/commit/aad0ec3567dc0c322f186f08bfc6e35ccc2de57c) | [After](surface-05/mcp-05.json) | [After](surface-05/doctor-native-runtime-05.json) |

The [previous report](surface-04.md) has the original host and test
details. The [QA update](https://github.com/jirawatp/Vayun/commit/47e2869faf66879a516d6bfebd954f9917b676c9)
adds numeric Windows process notifications only to the worker probes.

## Scope and release status

This is a Windows development build. Leave the installed app and MCP
client configuration unchanged. The general installer still contains
Python. A clean Windows system without Python, real desktop delivery,
other agent profiles, optional model inference and voice paths remain
part of the Phase 1 exit criteria.

- A local visual Handoff can use one of the checked foreground plans
  after Core claims the MCP request. Both admission and local approvals
  are required. Tests cover forged options, stale approvals, voice,
  cancellation, private prompts, plan suspension and step checks.
- MCP background Drive can propose one anchored scroll or a single
  drag between two client points. Clicks retain separate transport and
  continuation checks. The local Background planner remains restricted
  to a single left click after an approved read.
- The Win32 guard checks client coordinates, recipient hierarchy, PID,
  thread, class, enablement and geometry before and after inspection
  and again at dispatch. Synthetic protocol 6 tests include the
  minimum image point's unknown enablement, an unavailable semantic
  confirmation, unchanged foreground stamps, a thread-local position
  message and a temporary drag takeover panel. Missing evidence, focus
  changes, a disabled child, another process, stale or incomplete
  dispatch and uncertain cleanup remain failures.
- The driver protocol can prepare a local editor for keyboard actions
  before reporting what happened. The background path still refuses
  typing and shortcuts.
- Unanswered prompts now expire even with an idle mailbox. Tests cover
  the boundary and late answers. Drive rejects the pending step once.
  A planner task ends at the earlier of its deadline and the prompt
  lifetime. Unknown agent names cannot select the default planner.

These driver cases use source-derived fixtures. No live model,
desktop capture, real input, prompt approval on the user's behalf or
changes to the installed build were involved. The source available
beside the local driver build does not establish that it matches the
packaged executable byte for byte. No claim about the absence of
accessibility calls inside that binary follows from these tests.

## MCP Drive

The before trace comes from the previous isolated package. Each
`qa/bench_native_runtime.py` run used one long-lived process against a
simulated desktop, 96 reconnects, then 720 status operations in 24
batches. Each startup time is one sample without flushing caches.
The first response after discovery excludes creation and discovery.
Resource measurements are the final batch snapshot, in bytes except
for elapsed CPU time, handles and threads.

| Measurement | 04 | 05 |
|---|---:|---:|
| Create process, ms | 3678.4596 | 4319.2455 |
| Launch through first response, ms | 3695.3377 | 4333.8086 |
| First response after discovery, ms | 3.2742 | 2.0553 |
| Reconnect median, ms | 1.42605 | 1.3588 |
| Reconnect p95, ms | 1.7212 | 1.8404 |
| Warm status median, ms | 0.0874 | 0.06525 |
| Warm status p95, ms | 0.2078 | 0.1373 |
| Close, ms | 4.9185 | 4.0708 |
| cpu_ms | 109.375 | 140.625 |
| private | 2068480 | 2048000 |
| ws | 10690560 | 10719232 |
| peak_ws_sum | 10690560 | 10719232 |
| peak_commit_sum | 2068480 | 2048000 |
| read_bytes | 82337 | 82337 |
| write_bytes | 130507 | 130507 |
| threads | 7 | 7 |
| handles | 143 | 143 |
| Desktop executable, bytes | 14387200 | 14863360 |
| Staged package, bytes | 45702088 | 46178248 |

Process creation accounts for most of the paired change. The median
warm status time dropped by 25.3%. Private bytes fell by 20 KiB and
the package grew by 465 KiB. The size difference is in `vayun.exe`.
The measured entry point is the desktop executable in MCP mode. This
is not a startup measurement of the separate compact launcher or the
overlay. No processes, threads or handles remained after either run.

## Worker diagnostics

`qa/bench_local_visual.py --plan batch --pipe-only` builds a four-action
scenario with two approved images, three simulated model calls and
eleven prompts. `qa/bench_background_drive.py --pipe-only` verifies 31
refusals of a global click with no input. These are one-cold and
30-warm diagnostics using separate invocations of a Release test host.
Neither workload measures gesture delivery or a live Handoff. The
reported CPU and memory snapshots are at the end of the warm batch.
The before samples are the original 04 runs.

The 05 harness also subscribes to process notifications for its own
Windows job. It reads the queued counts after the measurements. This
does not launch an extra sampler. The harness never records process IDs
or command lines. Notifications can be missing. The job's lifetime and
active process counters still decide the original pass criteria.

| Measurement | 04 | 05 |
|---|---:|---:|
| Agent launch through first response, ms | 28120.7459 | 30355.4435 |
| Agent cold, ms | 4.995 | 8.2126 |
| Agent warm median, ms | 0.3899 | 0.616 |
| Agent warm p95, ms | 0.6205 | 0.8668 |
| Agent close, ms | 5.1719 | 6.4371 |
| Agent CPU, ms | 62.5 | 62.5 |
| Agent private bytes | 3272704 | 3420160 |
| Agent working set, bytes | 12537856 | 12496896 |
| Background launch through first denial, ms | 25951.0482 | 26048.9874 |
| First denial, ms | 0.1656 | 0.2268 |
| Warm denial median, ms | 0.0884 | 0.09755 |
| Warm denial p95, ms | 0.1697 | 0.1416 |
| Background close, ms | 5.1567 | 324.2912 |
| Background CPU, ms | 15.625 | 15.625 |
| Background private bytes | 1789952 | 1789952 |
| Background working set, bytes | 9703424 | 9719808 |

- 04 test host `c72887b17f61ca9044d35b8d391d6515d0ceff265e325d1c6d54940b9aeab4d8`
- 05 test host `2d0989ba0e46ae3a591a74d031d278a1076fac88cb2f3ec2e729c918798efccc`
- [Agent 04](surface-04/agent-04-pipe.failed.json) and [Agent 05](surface-05/agent-05-pipe.failed.json)
- [Background 04](surface-04/bg-04-pipe.json) and [Background 05](surface-05/bg-05-pipe.json)

**Both worker comparisons failed the process-count check.** All four
runs counted four lifetime processes instead of the expected two at
return from process creation. Two were active then, and only the runner
remained just before exit. For each 05 probe the job notifications
matched one worker start and exit and two extra start and exit pairs
without an abnormal-exit packet or an active-process-limit hit. There
was no leftover worker. This establishes neither the names of those
short-lived processes nor a link to antivirus activity.

Treat these measurements as diagnostic only. Warm median times rose
for both workloads, and the Agent's private bytes rose by 144 KiB.
The background host took 324.29 ms to close on this sample, up from
5.16 ms. There was no second launch to investigate that outlier.
Actual background delivery latency and resource usage remain unmeasured.

The background task's final `done` response took 2.5908 ms in 04 and
2.1771 ms in 05. The long interval began **after** that response. The
fixture does not start a desktop driver. Its close interval covers
closing stdin, the fixture acknowledging EOF, draining test output, the
OS reporting process exit and the job audit. The pipe-only run observed
no console, so the optional console wait did not apply. These samples
cannot isolate the source of the delay.

For the next run the instrumented background and Private harness records
`close_ns` for those four consecutive intervals, from closing stdin to
acknowledgement, through stdout EOF, process wait and the final job check.
The sum still determines `close_ms`. Each interval includes any scheduling
delay. This instrumentation was added after the paired runs. Neither
historical file has been rewritten or assigned an estimated split.

## Verification and limits

[Terminal job records](surface-05/jobs.csv) include the failed
reproductions and intermediate checks. The guard used a hard cap of
10% CPU and an aggregate committed-memory limit of at most 1,920 MiB,
one build job and one test thread. The two worker probes ran under
a 256 MiB parent job. Every new run had a cooldown, a free-memory
preflight and a timeout. The highest job peak was 1,799.8 MiB. The host's other programs and overall memory
use are outside the test job.

The first source-derived pointer fixtures failed against the earlier
validator (946 passed, 2 failed, 27 ignored). A compile attempt then
found five Rust pattern type errors. After correction, the native suite
passed 981 tests. Separate regression tests exposed an idle mailbox
without a prompt deadline and an unrecognized agent entering the
standard route. The final runs include the repaired cases. No rule
for monitoring manual input, refusing uncertain effects or limiting
processes was removed.

The Cargo commands used `--locked --offline --manifest-path src-tauri/Cargo.toml`.
The Release commands also used the Windows Rust flags, native Tauri
configuration and `src-tauri/native-release.toml`.

| Check | Outcome |
|---|---|
| `cargo test --lib --features native-runtime -- --test-threads=1` | 986 passed, 22 ignored |
| `cargo test --lib -- --test-threads=1` | 956 passed, 27 ignored |
| `cargo clippy --tests -- -D warnings` with and without `native-runtime` | Both passed |
| `scripts/build-windows-native-runtime.ps1 -Name native-runtime-05 -UseReleaseCache` then `-AuditOnly` | Both audits found 17 files and no Python runtime |
| `python -B -m unittest scripts.tests.test_native_runtime scripts.tests.test_local_visual_bench scripts.tests.test_private_drive_bench` | 21 passed at staging, 22 passed with the added close timing test |
| `qa/check_native_runtime.py` with an empty Demo profile | Exit 0 with local locator and cloud voice warnings |
| `cargo test --release --lib --features native-runtime --no-run` | Compiled, job peak 1,723.2 MiB |

Only the two synthetic benchmark cases ran on the Release test host.
The full Release suite stayed stopped after the earlier unexpected
[Windows restart](surface.md). Other ignored tests include opt-in timing,
OCR, driver and audio scenarios. The full `scripts/test.sh` matrix was
not run. The Rust `mcp_mode`, `update` and `doctor` integration suites
start many processes. The paced MCP and Doctor runs cover a subset.
The WebView and compatibility bridge were unchanged. TypeScript,
Vitest, bridge pytest and unrelated build-tool suites were omitted.
No model API, real keyboard or mouse, microphone, GPU comparison,
optional locator inference, clean VM, installer or rollback was tested.
