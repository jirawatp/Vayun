# Windows bar requests with a selected language

The Rust selectors previously declined every explicit response language.
The desktop sent these jobs to Python.
For matching local requests the desktop now binds the user's language
to a worker after confirming the provider, model and mode. The task
agent checks the same tag before asking for consent. A different
language gives the worker a different identity. The language name
comes from the eight built-in choices, never the request text or a
model response. A fixed instruction applies to the final message.
App names and literal input are unchanged.

An independent regression test on the language module from `main`
showed an escaped JSON field name could survive the Automatic fast path.
The first test setup used the wrong relative path for the included
fixture. A second referred to Thai, which that older enum lacked.
The shared English case reproduced the assertion failure.
All six isolated language tests now pass. The same fix applies to MCP commands
and to turning on voice. No new protocol events, destinations, model
keys or stored settings are required.

## Offline comparison

[bench_local_follow_up.py](../bench_local_follow_up.py) keeps the
request and the previous summary in English and sets Thai explicitly.
The reference asserts that Python names Thai in the preamble. The
candidate test checks a Thai-bound worker and a fresh consent question.
The two hosts use distinct greetings for the Thai workload, so a
previous test build cannot silently measure Automatic.

Each host uses a temporary profile, one first turn and 30 warm turns
per mode. The test never grants consent, connects to a real provider,
reads the person's screen or sends desktop input. Only Act includes
process launch in the separate launch measurement. Preparation covers
parsing the mode and follow-up and reaching either the Python agent
stub or the Rust consent question. The two boundaries differ. Stop
timing is separate. This measures session preparation and cancellation,
not the full application, task completion or answer quality.


### Release comparison

The release library test executable includes the full Rust library and
the normal optimized dependency set. Both hosts ran on the same Windows
machine. The Python reference used the unchanged staged interpreter.
This table compares separate processes with different startup work.
The production Rust worker runs inside Vayun. Neither launch figure is
the installed desktop's startup time.

| Metric | [Python](reply-before.json) | [Rust release](reply-release.json) |
|---|---:|---:|
| Process creation, ms | 53.8862 | 1,430.9703 |
| Ready, ms | 737.6713 | 1,464.5438 |
| Launch through first Act trial, ms | 738.5093 | 1,466.7588 |
| Host shutdown, ms | 71.501 | 33.3008 |
| Act first prepare / stop, µs | 420.6 / 123.2 | 1,772.4 / 5.2 |
| Dry first prepare / stop, µs | 384 / 86.5 | 884.7 / 5.7 |
| Guide first prepare / stop, µs | 259.6 / 90.8 | 580.7 / 3.7 |
| Act warm prepare median / p95, µs | 91.55 / 247.7 | 16.05 / 28.5 |
| Dry warm prepare median / p95, µs | 99.9 / 219.6 | 14.35 / 39.3 |
| Guide warm prepare median / p95, µs | 97.1 / 260.4 | 14.45 / 34 |
| Act warm stop median / p95, µs | 51 / 124.7 | 2 / 4.2 |
| Dry warm stop median / p95, µs | 53.95 / 106.7 | 1.9 / 3.9 |
| Guide warm stop median / p95, µs | 58.4 / 96 | 2 / 3.7 |
| CPU through last sample, ms | 484.375 | 31.25 |
| Peak commit sum, bytes | 23,670,784 | 4,096,000 |
| Peak working set sum, bytes | 39,886,848 | 20,361,216 |
| Last private bytes | 23,670,784 | 3,608,576 |
| Last handles / threads | 259 / 8 | 232 / 8 |
| Last read / write bytes | 4,067,469 / 1,624 | 12,193 / 1,500 |
| Leftover processes | 0 | 0 |

**Release gate still open.** Warm preparation, Stop, shutdown and sampled
CPU and memory improved in this trial. Each first preparation and the
initial launch took longer. Process creation accounts for most of the Rust
launch time. No antivirus cause was established. All first-use timings
are single samples. There is no matched full-app comparison for this
feature, clean VM result, GPU measurement or verification with a live
model. The earlier and frozen reference checks remain required.

### Isolated session result

One Windows run on 27 December 2026. Values below use microseconds
unless a different unit is shown. The first Rust host linked debug
dependencies and production Rust modules compiled for size with
`rustc --test -C opt-level=z`. It excluded Tauri and used the real
session, planner, approvals, input monitor, redaction and message parser.
A separate temporary launcher pinned the isolated binary by SHA-256
(`28EE33E5173EC1FAA0CBC861B8868405B5F729FE2868B4091C89C577693B877F`) and reused the same synthetic profile,
phase protocol, job accounting, output checks and process sampling.
It did not change which hosts the checked-in benchmark accepts.

| Metric | [Python](reply-before.json) | [Rust module with debug dependencies](reply-isolated.json) |
|---|---:|---:|
| Process creation, ms | 53.8862 | 20.7122 |
| Ready, ms | 737.6713 | 78.1252 |
| Launch through first Act trial, ms | 738.5093 | 83.2506 |
| Host shutdown, ms | 71.501 | 45.0625 |
| Act first prepare / stop | 420.6 / 123.2 | 4147.5 / 54.6 |
| Dry first prepare / stop | 384 / 86.5 | 2920.1 / 22.4 |
| Guide first prepare / stop | 259.6 / 90.8 | 5983.4 / 17.5 |
| Act warm prepare median / p95 | 91.55 / 247.7 | 172.8 / 908.3 |
| Dry warm prepare median / p95 | 99.9 / 219.6 | 157.25 / 433 |
| Guide warm prepare median / p95 | 97.1 / 260.4 | 132.65 / 146.1 |
| Act warm stop median / p95 | 51 / 124.7 | 12.35 / 20.3 |
| Dry warm stop median / p95 | 53.95 / 106.7 | 12.65 / 52.8 |
| Guide warm stop median / p95 | 58.4 / 96 | 11.45 / 13.8 |
| CPU through last sample, ms | 484.375 | 62.5 |
| Peak commit sum, bytes | 23,670,784 | 3,973,120 |
| Peak working set sum, bytes | 39,886,848 | 20,525,056 |
| Last private bytes | 23,670,784 | 3,473,408 |
| Handles / threads | 259 / 8 | 226 / 8 |
| Read / write bytes | 4,067,469 / 1,624 | 15,071 / 1,665 |
| Leftover processes | 0 | 0 |

**This comparison fails the gate.** All three first preparation times and
all warm preparation medians increased. Act and Dry preparation p95 also
increased. Both programs reported timings through pipes. The 41 additional
write bytes include the benchmark protocol. They do not establish file
writes by the product. CPU totals use Windows process counters with coarse
resolution. A single launch per host cannot establish repeatability.

## Reproduction and scope

Use the [Windows job guard](../../scripts/test_windows.py), a single
Cargo worker and one test thread. These runs capped the aggregate job
at 10% CPU and 1,920 MiB committed memory. The guard also checks system
commit pressure. Wait between host launches and leave security settings
alone. See the [job history](reply-jobs.csv) including failed attempts.

- `cargo check --locked --manifest-path src-tauri/Cargo.toml --tests`
  and `cargo clippy --locked --manifest-path src-tauri/Cargo.toml -- -D warnings`
  passed. Formatting was checked on the changed Rust files.
- The isolated planner test initially searched for words already present in
  the static rules. A unique synthetic recap distinguishes the two sources.
  The 42-test subset then passed. The first isolated session harness
  omitted the real MCP path selector needed by the redactor. Only the
  harness was changed to include it.
- Reference invocation under the guard
  `python -I -B qa/bench_local_follow_up.py --reference --thai --out build/first.json`.
  Supply fresh output names for each variant.
- The corrected isolated session suite passed 59 tests (one ignored,
  201 filtered). The filters were `native_agent::session::`,
  `native_agent::planner::`, `app::handoff::tests::` and
  `active::language::`. These counts overlap earlier subsets.
  The benchmark ran separately with `--ignored --exact` for
  `native_agent::tests::local_follow_up_benchmark` in the disposable profile.
- Apply `scripts/windows-rustflags.ps1`, then
  `cargo test --release --locked --manifest-path src-tauri/Cargo.toml --lib --config src-tauri/native-release.toml --no-run`.
  Use the Cargo-reported path for
  `python -I -B qa/bench_local_follow_up.py --rust EXE --thai --out build/second.json`.
  The first path check looked in an empty output directory. The build
  succeeded once and the host was launched once for this workload.
  SHA-256 was `74b35d2135f540191984f09bc89093e47108f04d01a3936bcccd97e7262edb62`.
- The same release library with `--no-fail-fast -- --test-threads=1`
  passed 757 tests, 16 ignored. The ignored follow-up measurement
  above ran separately. No live test was authorized for this comparison.
- The first Python benchmark suite found nine missing arguments in
  existing Automatic callers. The optional flag now defaults to Automatic.
  The helper for checking the Thai preamble is imported only when needed,
  after recording preparation and before timing Stop. The timed regions
  and measurement protocol are unchanged. New cases reject a mismatch
  between the selected language and either worker's greeting.
- `python -B -m unittest discover -s scripts/tests -p 'test_*bench*.py'`
  passed 22 cases after the compatibility fix.
- In `bridge`, `python -B -m pytest -q -m "not live" tests/test_languages.py tests/test_real_agent_language.py tests/test_request_language.py tests/test_session.py`
  passed 294 cases with seven dependency warnings.
- `npm.cmd run typecheck` passed. `npm.cmd run test -- --pool=threads --maxWorkers=1`
  passed 1,355 cases in 32 files.

This Windows run used the suites above instead of the Unix wrapper.
It excluded broad bridge and build-script discovery, the Rust debug
suite and integration binaries (especially repeated MCP launches),
other ignored measurements, Linux and macOS, real screen, input, voice,
model and API tests. The focused runs limit process starts and isolate
the opt-in feature. Do not promote it on this evidence.
