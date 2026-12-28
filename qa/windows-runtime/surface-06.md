# Windows Rust Guide, Private first look and background input

Keep the installed build. These measurements cover the isolated Windows
candidate. They do not qualify live input or the shipping installer.

| Package | Source on `vayun/preview` | Desktop MCP sample | File inventory and Doctor |
|---|---|---|---|
| 05 | [aad0ec35](https://github.com/jirawatp/Vayun/commit/aad0ec3567dc0c322f186f08bfc6e35ccc2de57c) | [Before](surface-05/mcp-05.json) | [Before](surface-05/doctor-native-runtime-05.json) |
| 06 | [48ae2f56](https://github.com/jirawatp/Vayun/commit/48ae2f56e637408e5c86216f7b32c5f31a5fcab3) | [After](surface-06/mcp-06.json) | [After](surface-06/doctor-native-runtime-06.json) |

## Coverage

- Private visual planning can propose an approved read before contacting
  a model. Offline tests use a fixed image, match explicit names in
  several languages and reject misleading names. They check that the
  proposal consumes a turn, cannot capture, cannot skip consent and
  still requires an approved image before inference.
- Local Guide accepts a single approved caption. Its decoder validates
  the entire list for the named app. The bar can present up to 16
  ordered suggestions. Tests cover wrong app, wrong mode, partial or
  extra fields, a missing or expired observation and an interruption
  mid-list. No suggestion is a desktop command. The Guide selector
  remains available when the visual Act switch is explicitly set.
- The opt-in Background bar can propose right clicks, double clicks,
  scrolling and dragging within the latest image. Synthetic tests
  exercise scope, both drag endpoints, rejected steps, explicit local
  approval, denial and duplicate answers.
- The optional MCP editor accepts bounded, addressed messages for a
  limited set of standard focused Unicode controls. The tests simulate
  control changes, password protection, unsupported keys, hidden text
  formatting, timeouts and interruption. They never send input on this
  machine. No claim about live focus retention, application delivery,
  multilingual rendering or responsiveness follows from them.

See [Windows options](../../docs/rust-migration.md#directed-background-input-on-windows)
and [data flow](../../docs/privacy.md). The compatibility installer,
additional policies, full Agent behavior, optional inference, live voice
and qualification on Windows without Python remain part of Phase 1.

## MCP Drive

Reuse the [05 trace](surface-05.md) as the baseline to avoid relaunching
the old executable. Each package has one launch, 96 reconnects and 720
status calls in 24 batches against a simulated desktop. No caches were
flushed. The resource figures are the last batch snapshot and include
cumulative CPU. The launch through the first response includes process
creation and discovery. The sample is too small to assign a cause to
any difference in startup or shutdown time.

| Measurement | 05 | 06 |
|---|---:|---:|
| Create process, ms | 4319.2455 | 4536.1987 |
| Launch through first response, ms | 4333.8086 | 4551.1175 |
| First response after discovery, ms | 2.0553 | 2.0546 |
| Reconnect median, ms | 1.3588 | 1.36655 |
| Reconnect p95, ms | 1.8404 | 1.6152 |
| Warm status median, ms | 0.06525 | 0.0657 |
| Warm status p95, ms | 0.1373 | 0.1301 |
| Close, ms | 4.0708 | 4.0508 |
| cpu_ms | 140.625 | 171.875 |
| private | 2048000 | 2072576 |
| ws | 10719232 | 10711040 |
| peak_ws_sum | 10719232 | 10711040 |
| peak_commit_sum | 2048000 | 2072576 |
| read_bytes | 82337 | 82337 |
| write_bytes | 130507 | 130507 |
| threads | 7 | 7 |
| handles | 143 | 143 |
| Desktop executable, bytes | 14863360 | 14899200 |
| Staged package, bytes | 46178248 | 46214088 |

The single launch through first response increased by 217.31 ms
(5.0%). Creation accounted for 216.95 ms of that difference. First
response after discovery changed by less than 0.001 ms. Reconnect and
warm status medians rose slightly while both p95 values improved.
Close was 0.02 ms faster. CPU rose by 31.25 ms and private bytes by
24 KiB. Working set fell by 8 KiB. The staged directory grew by
35 KiB. These measurements do not pass a no-regression gate.
No Python process or surviving child was observed on the MCP trace.

## Agent and Background

The two isolated Release probes used pipes without a console, one
worker launch per trace. The Agent processes a local four-input plan
with fixture images and three simulated model requests. The Background
trace calls for 31 global click denials with zero inputs. A full run measures
one cold operation and 30 warm operations. These common traces cover
overhead and regressions. They do not measure the new editor against
an actual application or the latency of a model service.

| Measurement | 05 | 06 |
|---|---:|---:|
| Agent launch through first response, ms | 30355.4435 | 27780.3494 |
| Agent cold, ms | 8.2126 | 5.9104 |
| Agent warm median, ms | 0.616 | 0.34045 |
| Agent warm p95, ms | 0.8668 | 0.7432 |
| Agent close, ms | 6.4371 | 4.6768 |
| Agent CPU, ms | 62.5 | 31.25 |
| Agent private bytes | 3420160 | 2985984 |
| Agent working set, bytes | 12496896 | 12480512 |
| Background launch through first denial, ms | 26048.9874 | unavailable |
| First denial, ms | 0.2268 | unavailable |
| Warm denial median, ms | 0.09755 | unavailable |
| Warm denial p95, ms | 0.1416 | unavailable |
| Background close, ms | 324.2912 | unavailable |
| Background CPU, ms | 15.625 | unavailable |
| Background private bytes | 1789952 | unavailable |
| Background working set, bytes | 9719808 | unavailable |

**Both worker process checks failed.** The 06 Agent finished its
simulated plan. The median dropped from 0.616 to 0.34045 ms and
CPU from 62.5 to 31.25 ms. Treat them as diagnostic measurements only.
The total process count was four at both creation and readiness.
Two processes were active, and one harness remained after exit.
There were no surviving workers.

The 06 Background runner observed four processes in total, including
three active at creation and two active at readiness. Its guard stopped
before the first operation. One process, the runner, remained after
cleanup. Only process creation (26,092.2996 ms) was timed. A first
denial, warm timings, CPU and close intervals cannot be inferred.
Those values are unavailable for 06. The initial launch also stopped
on unexpected counters and did not have the phase diagnostic yet.
No third launch was made.

Both 06 probes recorded two additional start packets and two paired
exits after the worker start packet. Neither recorded an abnormal exit
packet for those processes or a hit on the active process limit.

06 adds a Job Object snapshot after recording readiness and before
the first request. The end-to-end worker startup figure includes that
additional call. Cold and warm operation timers exclude it. Event
order is relative to the worker's start notification when present.
Packets give no identity, launcher relationship or cause of process
creation. No process names or IDs are saved. In pipe-only mode a valid
trace needs exactly two processes including the harness, no console
and no additional launches. A stable excess count is a failure even
when extra processes are gone by the first sample.

- 05 test host `2d0989ba0e46ae3a591a74d031d278a1076fac88cb2f3ec2e729c918798efccc`
- 06 test host `089e1d3f4ed05b739f999753ce0c4719d700edb283f48eda73068c8189a509dd`
- [Agent 05](surface-05/agent-05-pipe.failed.json) and [Agent 06](surface-06/agent-06-pipe.failed.json)
- [Background 05](surface-05/bg-05-pipe.json) and [Background 06](surface-06/bg-06-pipe.json)

## Checks and resource limits

The [job log](surface-06/jobs.csv) includes failed attempts. Run one
Windows Job Object at a time with a 10% CPU hard cap and 1,920 MiB
aggregate commit limit. The worker probes have an additional 256 MiB
outer limit. Use one Cargo job and one test thread. Allow at least
37 seconds for cooldown and pressure checks between jobs. The initial
new refusal test expected a failure event on a declined prompt. The
existing handler stopped the task. The corrected test requires that
stop, no new prompt and rejection of a duplicate answer.

The peak for all recorded jobs was 1,832.3 MiB during the final
native library test. The 256 MiB outer job remains in effect even
when a nested benchmark reports its own 1,920 MiB limit. The first
Background attempt stopped on job counters (4 total, 2 active,
0 terminated, no console) without a timing report. A synthetic
regression test exposed missing failure context. The
[measurement fix](https://github.com/jirawatp/Vayun/commit/82742385864d523e0306c8c414dd89ec3bc5bdcb)
preserves the failure phase and counters. Both benchmark tool suites
then passed all 25 tests. One additional Background measurement used
the same Release host with that change. The job log retains both attempts.

A second simulated regression reproduced the change from three to two
active processes with the same lifetime total of four. For subsequent
builds the harness can collect failed timings for that case if only two
processes remain at readiness and no new start occurs. Any excess
lifetime count still fails. The 26 harness tests passed after that change.
The new rule was tested on fixtures only. No 06 result was reclassified.

Cargo used `--offline --locked --manifest-path src-tauri/Cargo.toml`.
Release builds used the Windows Rust flags, native Tauri configuration
and `src-tauri/native-release.toml`. The cached release executable must
match its original hash before the staged MCP run.

| Command or check | Result |
|---|---|
| `cargo test --lib --features native-runtime -- --test-threads=1` | 1,017 passed, 22 ignored |
| `cargo test --lib -- --test-threads=1` | 980 passed, 27 ignored |
| `cargo clippy --tests -- -D warnings` with and without `native-runtime` | Both passed |
| `scripts/build-windows-native-runtime.ps1 -Name native-runtime-06 -UseReleaseCache` and `-AuditOnly` | Both audits found 17 files without Python |
| `python -B -m unittest scripts.tests.test_native_runtime scripts.tests.test_local_visual_bench scripts.tests.test_private_drive_bench` | 27 passed |
| `qa/check_native_runtime.py` with an empty Demo profile | Exit 0 with warnings for the local locator and cloud voice |
| `cargo test --release --lib --features native-runtime --no-run` | Compiled, job peak 1,768.3 MiB |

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
