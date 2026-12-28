# Rust Private visual tasks, Classic and directed clicks on Windows

**Keep the installed application unchanged.** This comparison covers two
isolated x64 development packages on the same Windows machine. It does not
certify the default installer, performance parity or Phase 1 completion.
The [earlier comparison](surface.md) records the transition from 02 to 03
and the host restart. Both 03 and 04 measurements below followed that restart.

| Stage | Source | MCP trace | Staged files |
|---|---|---|---|
| 03 | [1b5f1480](https://github.com/jirawatp/Vayun/commit/1b5f148039dfc6f532c658e39fd4f90431de1bfc) | [Before](surface/mcp-after.json) | [Audit](surface/doctor-native-runtime-03.json) |
| 04 | [0cc2a860](https://github.com/jirawatp/Vayun/commit/0cc2a86065a5a90ef330beaf60a64f7036cb60e5) | [After](surface-04/mcp-04.json) | [Audit](surface-04/doctor-native-runtime-04.json) |

## Scope

- Private visual Act binds the local planner to one saved foreground app.
  Mock responses cover another app, wrong frame, a completed or failed
  turn, no recap or notes, app names as data, language selection, changes
  in settings, stale answers and requests from the wrong owner.
- Classic accepts a fresh local foreground request. Tests cover Guide,
  Dry, text Act, image Act, invalid modes and cancellation on an edit.
  The standalone Doctor checks launcher and model prerequisites before
  a requested ping. The tests used fake pings.
- A [driver handshake](surface-04/dispatch-hello.json) reports directed
  input and dispatch evidence v1 with global input off. No desktop was
  enumerated or acted on. Only fixtures exercise authorization, right
  click, double left click, the receipt and the decision to stop when
  a receipt is incomplete. This does not establish actual delivery by
  the bundled Windows driver or whether its internals use accessibility.

### Passive receipt fixture

The separate [covered-window witness](../foreground-target/covered.md)
was added after the package build. Its Clippy command passed and its
three state-machine tests passed with zero ignored. The fixture job
had a 768 MiB aggregate limit and peaked at 319.9 MiB. No window was
opened. This opt-in QA binary is absent from both packages.

## MCP Drive

Run `qa/bench_native_runtime.py` on each package with one long-lived
MCP process, the same simulated desktop, 96 reconnects and 720 status
calls in 24 batches. Each cold figure is one sample with no cache flush.
The first call excludes process creation and discovery. Memory and I/O
are bytes at batch 24. CPU is cumulative over the measured process tree.
No worker, thread or handle remained after shutdown.

| Measurement | 03 | 04 |
|---|---:|---:|
| Create process, ms | 12107.4095 | 3678.4596 |
| Launch through first response, ms | 12132.0225 | 3695.3377 |
| First response after discovery, ms | 2.4239 | 3.2742 |
| Reconnect median, ms | 1.35775 | 1.42605 |
| Reconnect p95, ms | 1.8956 | 1.7212 |
| Warm status median, ms | 0.07555 | 0.0874 |
| Warm status p95, ms | 0.2089 | 0.2078 |
| Close, ms | 3.8441 | 4.9185 |
| cpu_ms | 93.75 | 109.375 |
| private | 2064384 | 2068480 |
| ws | 10780672 | 10690560 |
| peak_ws_sum | 10780672 | 10690560 |
| peak_commit_sum | 2064384 | 2068480 |
| read_bytes | 82337 | 82337 |
| write_bytes | 130507 | 130507 |
| threads | 7 | 7 |
| handles | 143 | 143 |
| Desktop executable, bytes | 14409728 | 14387200 |
| Staged package, bytes | 45724616 | 45702088 |

The smaller executable reduced the staged size by 22 KiB. Creation
dominated the apparent startup improvement. One sample cannot explain
the cause or establish a repeatable cold-start change. The first
operation after discovery, warm median, median reconnect and close
were slower. The p95 measures and working set were lower. Private
commit increased by 4 KiB. CPU time increased by 15.625 ms, a single
observed counter increment. No individual improvement offsets a worse
or unverified result under this migration's acceptance criteria.

## Worker diagnostics

Run `qa/bench_local_visual.py --plan batch --pipe-only` and
`qa/bench_background_drive.py --pipe-only` once per corresponding
Release test binary. Each scenario uses one host with one cold and
30 warm operations. The driver, user input and provider are simulated.
The Agent case builds two image requests and three replies with 11
approval prompts per four simulated actions. The background case
rejects 31 global clicks without dispatch. It does not measure delivery
of an approved click to a covered window.

- [Agent 03](surface-04/agent-03-pipe.failed.json) and [Agent 04](surface-04/agent-04-pipe.failed.json)
- [Background 03](surface-04/bg-03-pipe.json) and [Background 04](surface-04/bg-04-pipe.json)
- 03 host `880016cc74e583b70ffbca2900e9766cec58fafaf420f6a855e5647c962f243e`
- 04 host `c72887b17f61ca9044d35b8d391d6515d0ceff265e325d1c6d54940b9aeab4d8`

**All four process checks failed.** The pipe-only option removes the
worker's hidden console and leaves the original acceptance check intact.
The job began with the runner alone. At return from process creation
each trace already counted four lifetime processes, two active and
none terminated by the job. Two were expected. Cold and warm samples
still had two active processes and shutdown returned to the runner alone.
The two extra launches occurred before the first scenario command.
Their source is unknown. There is no evidence attributing them to the
model, the driver or antivirus software. No process remained after
shutdown. Use the following timings only as diagnostics. CPU and memory
rows show the cumulative CPU and memory snapshot after 30 warm calls.

The new host took less time in the first simulated plan and first denial.
Median and p95 were worse after warmup on both scenarios. In the Agent
trace private commit increased by 268 KiB. Neither trace is a benchmark
of the new Classic or Private mode against the Python agent.

| Measurement | 03 | 04 |
|---|---:|---:|
| Agent launch through first response, ms | 26536.2547 | 28120.7459 |
| Agent cold, ms | 7.4196 | 4.995 |
| Agent warm median, ms | 0.35995 | 0.3899 |
| Agent warm p95, ms | 0.5949 | 0.6205 |
| Agent close, ms | 5.2885 | 5.1719 |
| Agent CPU, ms | 31.25 | 62.5 |
| Agent private bytes | 2998272 | 3272704 |
| Agent working set, bytes | 12505088 | 12537856 |
| Background launch through first denial, ms | 25870.7407 | 25951.0482 |
| First denial, ms | 0.1984 | 0.1656 |
| Warm denial median, ms | 0.08525 | 0.0884 |
| Warm denial p95, ms | 0.1233 | 0.1697 |
| Background close, ms | 4.7345 | 5.1567 |
| Background CPU, ms | 15.625 | 15.625 |
| Background private bytes | 1789952 | 1789952 |
| Background working set, bytes | 9715712 | 9703424 |

## Checks and limits

[Job log](surface-04/jobs.csv) contains final records, including unsuccessful
attempts. Tests, builds and benchmarks ran one at a time under a 10% CPU
hard cap and an aggregate commit limit of 1,920 MiB or less. Each run had a deadline,
a memory pressure guard and a delay before the next launch. The largest
recorded job peak was 1,778.8 MiB. No stress loop was used.

The initial 04 Agent preflight stopped before starting the benchmark
(exit 17, no job receipt). The host was at 70.6% physical memory use
on the next check, with 14,435 MiB free. For the two short 04 traces
only, the runner set a tighter 256 MiB job limit, kept the 12 GiB
free physical memory and commit headroom checks, and used 74% as the
preflight cutoff. A nested benchmark job can also report its own 1,920 MiB limit.
The stricter parent still covers the tree. The 03 traces peaked below
71 MiB. The repository
pressure watchdog remained active throughout.

The Rust commands used `src-tauri/Cargo.toml`, locked offline dependencies,
one Cargo job and one test thread. Release builds used the native Tauri
overlay, Windows Rust flags and `src-tauri/native-release.toml`.

| Check | Outcome |
|---|---|
| `cargo test --lib --features native-runtime` | 965 passed, 22 ignored |
| `cargo test --lib` | 938 passed, 27 ignored |
| `cargo clippy --tests -- -D warnings`, with and without `native-runtime` | Both passed |
| `cargo test --release --lib --features native-runtime --no-run` | Compiled, peak 1,706.2 MiB |
| `scripts/build-windows-native-runtime.ps1 -Name native-runtime-04 -UseReleaseCache` then `-AuditOnly` | 17 files, both audits passed, no Python artifacts |
| `python -B -m unittest scripts.tests.test_native_runtime scripts.tests.test_local_visual_bench scripts.tests.test_private_drive_bench` | 20 passed |
| `qa/check_native_runtime.py` with an empty Demo profile | Healthy with optional locator and cloud voice warnings |

The first debug run found a test that tried to reuse a planner after
a cross-app refusal. The corrected test verifies a zero remaining budget
and starts a new planner. The original refusal remains terminal.

The full Release test suite was left stopped after the earlier Windows
restart. Only the two offline fixtures ran on the new Release test host.
The entire `scripts/test.sh` matrix was not run. The Rust integration
tests `mcp_mode`, `update` and `doctor` launch many processes. Spaced
MCP and Doctor samples covered part of their behavior. The WebView,
compatibility bridge and remaining build tools were unchanged, so
TypeScript, Vitest, bridge pytest and unrelated script tests were omitted.
No live model calls, microphones, locator inference, real input, GPU
comparison, clean Windows VM, installer or rollback were exercised.
The ordinary release still needs Python for unsupported Agent, inference,
voice and desktop routes.
