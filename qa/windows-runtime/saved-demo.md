# Timed Demo Handoff with inactive voice and input settings

A silent Demo can have both background input and early voice start saved
from a different profile. Windows already turns off background input for
a scripted agent, and the fake backend creates no live speech session.
The previous selection logic still started the Python interpreter.
The new selection uses an in-memory profile only during worker selection.
Requests to actually run in the background, start early or steer a task
are still ineligible for the timed script. Task policy, Private mode,
voice approvals, a microphone, a requested or active voice session and
a realtime planner exclude the new profile. Driver and Handoff rollback
switches keep their separate scopes.

This profile also works for the bar and Demo Drive. The paired measurement
below covers remote Handoff at the Agent boundary only. It does not
include app setup, a remote socket, WebView startup or MCP client launch.
The in-memory admission test also checks a claimed remote request and
stops during the first held step. Stopping a task is distinct from
cancelling a wait for its result.

## Host comparison

The [client](../bench_ui_demo.py) passes only the fixed four-step
script to a [test host](../../src-tauri/src/agent/demo_bench.rs) under a
temporary profile with no working key or model. The reference uses the
staged Python script and explicitly disables actual background input.
The candidate must select the native Handoff worker. The harness
checks the worker type and generation, titles, prompt buttons, counts,
summary and child processes. Each worker runs one cold and two warm tasks.
The fixed affirmative replies are for these simulated menu and export
steps only. No desktop connection, capture helper or live input is used.

The Python step delay is 1,000 ms. The existing timed Rust overlay
holds a step for 984 ms. This accounts for 64 ms per completed script
before scheduling effects. First response precedes that delay. Total
times include simulated waiting. CPU and memory snapshots cover the
family through the last warm task, excluding the measuring client.

| Demo Handoff | [Python](breeze-handoff-reference.json) | [Rust](breeze-handoff-rust.json) |
|---|---:|---:|
| Process creation, ms | 9.382 | 8.678 |
| Ready, ms | 36.019 | 35.293 |
| Launch to first response, ms | 516.510 | 35.885 |
| First response after ready, ms | 480.488 | 0.589 |
| First task after ready, ms | 4504.935 | 3969.784 |
| Warm first response median, ms | 6.351 | 0.298 |
| Warm done median, ms | 4007.613 | 3955.486 |
| Close, ms | 11.184 | 4.864 |
| Total CPU, ms | 687.500 | 46.875 |
| Private bytes | 33546240 | 3485696 |
| Sum of peak commits, bytes | 39849984 | 3829760 |
| Processes at last sample | 4 | 2 |

Both hosts completed all three tasks, with exactly six questions and
twelve simulated steps. The reference used one interpreter and the
candidate used none. Neither left child processes. First response and
memory use improved in this pair. The warm duration difference is
smaller than the difference in scheduled delays and does not establish
an improvement in the worker's execution time. Two warm tasks are
insufficient for a tail estimate. The broader installation gate remains
open, including the earlier [desktop measurements](iris-package.md).

## Checks

The optimized test host SHA-256 was
`7619657F354371692C20969A9BD6A6606957E1EDF21FDAD31F941D23D16E17E0`. The two commands used
`qa/bench_ui_demo.py --saved-demo` with `--reference` or `--rust` and
separate fresh output files. No user profile, credential or real task
entered the comparison.

The [job ledger](breeze-jobs.csv) uses one Windows Job Object at a time
with 10% CPU and 1,920 MiB aggregate commit. There was a readiness check
twice between jobs. The peak observed for this change was 1,548.3 MiB.

- `cargo test --locked --manifest-path src-tauri/Cargo.toml --lib --no-fail-fast -- --test-threads=1`
  passed 814 and ignored 20.
- `cargo clippy --locked --manifest-path src-tauri/Cargo.toml --tests -- -D warnings` passed.
- The library suite with `--release --config src-tauri/native-release.toml`
  and Windows release flags passed 814 and ignored 20. Release includes
  the added Stop check and omits a debug-only test.
- `rustfmt --edition 2021 --config skip_children=true --check` covered
  the Handoff selector and benchmark host. Existing formatting elsewhere
  in `app.rs` was preserved.

On Windows, relevant checks ran directly. The [previous check](selective-drive.md)
records the affected Python and UI suites. The Unix wrapper, type check,
other UI, bridge and script tests were skipped for this Rust-only selection
change and its test harness. The other ignored benchmarks and the separate
`mcp_mode`, `doctor` and `update` integration suites were omitted to avoid
repeated launches. No live voice, real input, provider API, installation
or VM tests ran. The full application still carries the Python fallback.
Cloud Handoff remains experimental.
