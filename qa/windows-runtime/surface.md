# Native Agent and directed window input on Windows

**Hold installation.** This Windows x64 development comparison uses the
native-only release package at `ab7c6310` as the immediate reference. The
installed application and compatibility installer were left intact. The
candidate is a separate directory. This is a development measurement.
It does not qualify a release or complete Phase 1.

## What ran

- Exactly one driver handshake succeeded with global input off. The
  [selected capability results](surface/hello.json) include protocol 6
  native directed fallback and click pipeline v3. The first probe used
  a nonzero initial ID and the second closed the input pipe before a
  response was available. Both failed and were kept in the job log.
  The final probe used ID zero with stdin open until the reply. No
  window enumeration, inspection, capture or input was requested.
- Mocked Rust tests cover the saved Background mode, independent input
  preference, consent, blocked model actions, wrong window, stale image,
  typed cloud requests, revocation, route selection and dispatch receipts.
  A separate fixture checks local 25 by 25 pixel comparisons around OCR
  targets. No real cloud or local provider, microphone or desktop input ran.
- All builds, tests and benchmarks ran serially in Windows Job Objects
  capped at 10% CPU and 1,920 MiB committed memory across descendants.
  [Job results](surface-jobs.csv) include failed attempts. The initial
  debug test compiles exhausted this limit, including a trial with 256
  code generation units. We kept the limits and shared the fixture event
  callback type to avoid compiling a full Agent for every mock closure.
  The production callback stays direct. A subsequent test exposed invalid
  test action spellings. Both were corrected to the public MCP grammar.
- Initial Clippy caught a borrowed command conversion in the cloud
  selector. Both configurations were checked again with warnings denied.
  Disabled tests include opt-in benchmarks, OS OCR and live audio tests.
  Relevant offline benchmarks ran separately, with pauses between launches.

## MCP Drive

The [reference desktop](surface/mcp-before.json) and the [Rust build](surface/mcp-after.json)
each ran `qa/bench_native_runtime.py` with a simulated app. One process
performed 96 reconnects and 720 status calls. Memory and I/O are in bytes,
CPU time is cumulative through batch 24. WS means working set. The process
tree returned to zero handles, threads and processes in both runs.

| Measurement | Before | After |
|---|---:|---:|
| Process creation, ms | 271.1041 | 12107.4095 |
| Launch through first call, ms | 287.4773 | 12132.0225 |
| First call, ms | 2.1099 | 2.4239 |
| Reconnect median, ms | 1.36975 | 1.35775 |
| Reconnect p95, ms | 1.8946 | 1.8956 |
| Warm status median, ms | 0.0836 | 0.07555 |
| Warm status p95, ms | 0.144 | 0.2089 |
| Close, ms | 5.5791 | 3.8441 |
| cpu ms | 156.25 | 93.75 |
| private | 2043904 | 2064384 |
| ws | 10752000 | 10780672 |
| peak ws sum | 10752000 | 10780672 |
| peak commit sum | 2043904 | 2064384 |
| read bytes | 82337 | 82337 |
| write bytes | 130507 | 130507 |
| threads | 7 | 7 |
| handles | 143 | 143 |
| Desktop executable, bytes | 14254080 | 14409728 |
| Package, bytes | 45568968 | 45724616 |

Process creation accounts for most of the cold start. The new binary
took an extra 11.84 seconds just to create the process. The first call
after discovery took an extra 0.314 ms. Status median and shutdown improved
but the p95, working set, commit and package size increased. The
[staged inventory](surface/doctor-native-runtime-03.json) accounts for
all 155,648 additional bytes in the desktop executable.

## Agent and background diagnostics

The [before](surface/agent-before.failed.json) and [after](surface/agent-after.failed.json)
Agent traces use `qa/bench_local_visual.py --plan batch`. Each simulated plan
has four inputs, three model replies, two images and eleven prompts.
The [before](surface/bg-before.json) and [after](surface/bg-after.json)
background traces use `qa/bench_background_drive.py`. The read-only worker
rejected 31 global clicks in each run and dispatched none. Each worker
measured one cold operation and 30 warm operations. These checks do
not measure the latency of a real background click or a model service.

**All four traces failed the process count check.** Each job counted
five processes over its lifetime. Three were expected and three were
active during each sample. Only the runner was active on exit. The
two additional launches were not identified. Neither the reboot nor
these observations establish antivirus involvement. Treat the
numbers below as diagnostics only. Resource rows use the warm sample.

| Measurement | Before | After |
|---|---:|---:|
| Agent launch through first response, ms | 26205.9027 | 26294.897 |
| Agent cold, ms | 7.9427 | 150.5881 |
| Agent warm median, ms | 0.33575 | 0.52885 |
| Agent warm p95, ms | 0.7507 | 0.6318 |
| Agent close, ms | 35.4459 | 29.3433 |
| Request bytes | 351338 | 351218 |
| Background launch through first refusal, ms | 26522.7927 | 29996.8565 |
| Background cold refusal, ms | 0.2043 | 0.135 |
| Background warm median, ms | 0.0887 | 0.06305 |
| Background warm p95, ms | 0.1295 | 0.1082 |
| Background close, ms | 30.724 | 550.6843 |
| Agent cpu ms | 109.375 | 93.75 |
| Agent private | 4689920 | 4890624 |
| Agent ws | 21655552 | 21458944 |
| Agent peak ws sum | 22126592 | 21929984 |
| Agent peak commit sum | 5304320 | 5230592 |
| Background cpu ms | 31.25 | 31.25 |
| Background private | 3350528 | 3379200 |
| Background ws | 18759680 | 18608128 |
| Background peak ws sum | 18759680 | 18608128 |
| Background peak commit sum | 3407872 | 3428352 |

Release library test hosts by SHA-256

- Reference `78cfcfdb5755d5e0be26db24baa699f7c0c4973a4e61810d973be5c1651ca088`
- Candidate `880016cc74e583b70ffbca2900e9766cec58fafaf420f6a855e5647c962f243e`

## Validation

Source is [1b5f1480](https://github.com/jirawatp/Vayun/commit/1b5f148039dfc6f532c658e39fd4f90431de1bfc).
Rust commands used the locked manifest at `src-tauri/Cargo.toml`,
offline mode, one Cargo job and one test thread. The release host used
the repository Windows flags, native Tauri overlay and
`src-tauri/native-release.toml`. All tests below are offline.

| Check | Result |
|---|---|
| `cargo test --lib` | 930 passed, 27 ignored |
| `cargo test --lib --features native-runtime` | 948 passed, 22 ignored |
| `cargo clippy --tests -- -D warnings` with and without `native-runtime` | Both passed |
| `cargo test --release --lib --features native-runtime --no-run` | Compiled, peak 1,727.1 MiB |
| Full Release library tests | Interrupted, 115 successful lines before the log ended |
| `scripts/build-windows-native-runtime.ps1 -Name native-runtime-03 -UseReleaseCache` and `-AuditOnly` | Passed both checks, 17 files, no Python |
| `python -B -m unittest scripts.tests.test_native_runtime scripts.tests.test_private_drive_bench scripts.tests.test_local_visual_bench` | 19 passed |
| `qa/check_native_runtime.py` with a fresh demo profile | Healthy, optional local locator and cloud voice warnings |

The host restarted unexpectedly between the before and after traces.
Windows events 41 and 6008 record an unclean shutdown. The recorded
bugcheck value was zero. There was no terminal status from the interrupted
job. Its last sample recorded 3.06 CPU seconds over 755.6 seconds and
64.4 MiB peak job memory. That does not establish a cause. The two
unsuccessful debug builds peaked at 1,924.3 and 1,920.2 MiB as reported
by job accounting. Both remained below 2 GiB. The passing native debug
build peaked at 1,741.5 MiB. Later jobs used shorter deadlines.
The Release suite was not restarted.

The full `scripts/test.sh` matrix was not run. Rust integration suites
`mcp_mode`, `update` and `doctor` repeatedly launch executables.
We used paced MCP and Doctor checks and left installation alone. TypeScript
typechecking, Vitest, bridge pytest and unrelated build-script tests were
outside this Rust change. Real covered-window input, model requests,
audio, locator inference, a clean Windows VM without Python, installation
and rollback have no new evidence. The compatibility package still needs
Python for the other general Agent, live voice and optional inference paths.

A single launch per build, a reboot and unqualified process counts cannot
establish latency parity. No frozen-baseline replay, long-running load or
GPU comparison was attempted. Each missing result blocks release.
