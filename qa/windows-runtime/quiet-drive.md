# Foreground Drive with early speech enabled and the microphone off

The previous [Windows startup and Drive selector](../../src-tauri/src/app.rs)
treated a saved early speech preference as a reason to load Python even
when there was no speech to process. The app now defers that launch when
the native selector is registered and the profile is eligible. An admitted
MCP task can use the same foreground worker as one without the preference.
The stored setting, command, approval policy and chosen model stay intact.
Opening voice and starting Handoff keep their existing worker selection.

The [Agent](../../src-tauri/src/agent.rs) checks the source of the command
and pending voice state, including the interval before a stale worker is
retired. [Tests](../../src-tauri/src/app/quiet_drive_tests.rs) exercise
a pending voice request, a new microphone setting between tasks, cancellation
while a read needs approval, an intervening voice request, and the start
after cancellation. No test sends an approval or a desktop input.

## Comparison

The [controller](../bench_quiet_drive.py) starts one [release library
test host](../../src-tauri/src/app/drive_bench.rs) per version with an
empty temporary profile and no inherited credentials. Both call
`prepare_bridge` with the same local model setting, MCP enabled,
early speech enabled, microphone off and no active voice session.
The baseline is `e946d0a2`, before changing worker selection. A
request to start a process in that build substitutes the packaged,
confined fake bridge for the real agent. The new host fails if a
process invocation is requested. Neither host has a working driver
or model. The native input monitor uses synthetic test state.

Every task receives a thinking event, refuses a competing Drive as
busy and stops the first task. The host checks all three events and
task identities using `Agent::send_remote` and `Agent::send`. The
host records the first task separately from 30 warm tasks on the same
worker. There is one second of idle time after the warm tasks. Closing
uses the production Agent restart path.

The ready marker means bridge preparation returned. A freshly created
Python child may still be importing modules. Launch through first task
includes the ready snapshot. Host task timings exclude process sampling
and controller IPC. Warm p95 uses nearest rank. CPU milliseconds are
increments per phase at the operating system's measurement resolution.
Bytes for private memory, working set (ws), summed process peaks and
cumulative I/O include the host, its optional worker and their consoles.
The controller is excluded.

| Metric | [Before](quiet-drive-before.json) | [After](quiet-drive-after.json) |
|---|---:|---:|
| Creation of test host ms | 28178.7038 | 28442.6634 |
| Launch to preparation return ms | 28216.409 | 28476.8774 |
| Launch through first task ms | 31772.2414 | 28488.4174 |
| First task in host ms | 3017.4222 | 0.4255 |
| First task with controller IPC ms | 3017.7603 | 0.71 |
| Warm median ms | 0.27935 | 0.06120 |
| Warm p95 ms | 11.5414 | 0.1095 |
| Warm batch wall ms | 538.9717 | 2.4185 |
| Idle interval ms | 1010.1848 | 1004.209 |
| Close ms | 10.5279 | 5.1856 |
| ready CPU ms | 31.25 | 31.25 |
| ready private | 5193728 | 3354624 |
| ready ws | 28516352 | 18321408 |
| ready peak commit sum | 5324800 | 3403776 |
| ready peak ws sum | 28516352 | 18321408 |
| ready threads | 13 | 8 |
| ready handles | 343 | 232 |
| ready processes | 4 | 2 |
| ready python | 1 | 0 |
| ready console | 2 | 1 |
| ready read bytes | 1974 | 954 |
| ready write bytes | 35 | 35 |
| cold CPU ms | 406.25 | 0 |
| cold private | 31092736 | 3403776 |
| cold ws | 64299008 | 18935808 |
| cold peak commit sum | 38887424 | 3452928 |
| cold peak ws sum | 71266304 | 18935808 |
| cold threads | 17 | 9 |
| cold handles | 511 | 232 |
| cold processes | 4 | 2 |
| cold python | 1 | 0 |
| cold console | 2 | 1 |
| cold read bytes | 4665509 | 959 |
| cold write bytes | 293 | 62 |
| warm CPU ms | 0 | 0 |
| warm private | 31096832 | 3420160 |
| warm ws | 64323584 | 18972672 |
| warm peak commit sum | 38887424 | 3452928 |
| warm peak ws sum | 71270400 | 18972672 |
| warm threads | 17 | 9 |
| warm handles | 511 | 232 |
| warm processes | 4 | 2 |
| warm python | 1 | 0 |
| warm console | 2 | 1 |
| warm read bytes | 4672408 | 964 |
| warm write bytes | 7422 | 266 |
| idle CPU ms | 15.625 | 0 |
| idle private | 31096832 | 3420160 |
| idle ws | 64323584 | 18972672 |
| idle peak commit sum | 38887424 | 3452928 |
| idle peak ws sum | 71270400 | 18972672 |
| idle threads | 17 | 9 |
| idle handles | 511 | 232 |
| idle processes | 4 | 2 |
| idle python | 1 | 0 |
| idle console | 2 | 1 |
| idle read bytes | 4672408 | 964 |
| idle write bytes | 7422 | 266 |
| Surviving children | 0 | 0 |

The [previous run](quiet-drive-before.json) had a Python worker and
two consoles alongside its host. The [updated run](quiet-drive-after.json)
had only its host and one console at all four checkpoints. Both handled
31 tasks, rejected 31 competing tasks and stopped 31 times without a
surviving child. Idle private memory fell by 26.4 MiB and warm median
task time fell by 78.1%. CPU deltas reported as zero are below the
resolution of the measured counters.

**Installation stays on hold.** Launch through the first completed
task fell by 3.28 s, while process creation alone took 0.26 s longer.
The reference also had a single warm sample of 518.52 ms. Both
runs spent more than 28 s creating the test process. A single launch
of each library test cannot identify the cause or predict installed
desktop startup. No scanner setting was changed. Other gates, including
[voice startup and memory](voice-budget.md), have yet to pass.

## Reproduction and scope

[Resource counters](quiet-drive-jobs.csv) cover the complete Windows
Job Object for each serial invocation with a 10% CPU cap, a 1,920 MiB
committed memory cap and 32 processes. Cargo and the Rust tests each
used one worker. Separate preflight headroom checks and a timer
spaced launches. No installation or live device interaction occurred.

1. Use the existing Windows runtime staged from `0f1a0505` and the
   baseline test source in `e946d0a2`. For each version, load the
   remapping flags from `scripts/windows-rustflags.ps1`, then compile
   the test host with `cargo test --release --config src-tauri/native-release.toml --locked --manifest-path src-tauri/Cargo.toml --lib --no-run --message-format=json-render-diagnostics`.
   Use the one library test executable reported by Cargo. The baseline
   and updated executable may occupy the same path. Measure the baseline
   before building its replacement.
2. Run the isolated development interpreter with
   `-I -B qa/bench_quiet_drive.py --reference EXE --out build/quiet-drive/before.json`
   on the previous host. Use `--rust EXE --out build/quiet-drive/after.json`
   on the candidate. Each label checks the worker selected by that
   build. Neither label forces a different selector.
3. On the updated code, `cargo test --locked --manifest-path src-tauri/Cargo.toml --lib --no-fail-fast -- --test-threads=1`
   passed 884 tests, with 25 ignored including separate benchmark
   hosts. `cargo clippy --locked --manifest-path src-tauri/Cargo.toml --tests -- -D warnings`
   passed. After adding the queued voice request assertion, the
   release host ran `app::quiet_drive_tests:: --test-threads=1`.
   All four passed, including the newly extended confirmation test.

| Test host | SHA-256 |
|---|---|
| Previous | `4B8DA0852C8F2C330058D1C946073A390D02E6D6957C6C69F8A80B79FA6B332A` |
| Updated | `A868D4221F380CF7CFCC22DCDD55D41954EBA6F6554F02B7E64C744DADCA6658` |

This is an offline Windows Agent measurement. It excludes real devices,
models, keys, GUI launch, live MCP clients, screen capture, desktop
input and the installer. The feature changes Rust task routing.
The unrelated UI checks (TypeScript and Vitest), Python bridge and
packaging suites and Linux Xvfb replay were not repeated. Additional
executable suites for MCP mode, doctor, update and stress were left
out to avoid launching multiple programs in quick succession. The
full POSIX `scripts/test.sh` and clean VM verification remain open.
