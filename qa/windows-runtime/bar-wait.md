# Checked waits in Windows local visual plans

In the opt-in bar planner, a `wait` holds the next local verification
read for up to ten seconds. The [parser](../../src-tauri/src/mcp_native/plan/local.rs)
uses the same time bounds as MCP. A wait has no input target. All
subsequent input targets must still bind to the original visible lines.

The [planner](../../src-tauri/src/native_agent/planner/batch.rs) charges
two turns in the existing budget and checks the task deadline. The
[worker](../../src-tauri/src/native_agent/input_monitor.rs) waits on its
existing mailbox. It continues to check user activity and driver idle
time. There is no capture, model call or input during a delay. Waking
can offer only one new question. The approved local read must show the
requested change in the same window. Pause, Stop, a settings change or
a revised request invalidates the pending plan. The timer cannot grant
approval, restart the task or outlive the plan.

## Regression measurement

**The comparison failed the process check.** Both hosts accumulated five
processes where three were expected. Three were active during sampling
and one remained at the exit sample (the controller). The cause is
unknown. The runner returned a nonzero exit and saved diagnostics only.
A single new host was used. The earlier sample is the checked path from
[the previous comparison](bar-plan.md), committed at `65584e30`.

The four-click workload is unchanged. A first trial and 30 warm trials
in each Windows debug host exercise simulated local responses, including
the new prompt. They exclude actual wait durations. The previous
planner could not accept a planned wait. Deadline and cancellation
coverage uses synthetic timestamps in the tests below. There is no
measured claim about timer precision on an interactive desktop.

| Metric | [Prior plan](barplan-batch.failed.json) | [With wait support](barwait-after.failed.json) |
|---|---:|---:|
| Process count check | failed | failed |
| Simulated requests | 3 | 3 |
| Requests with a PNG | 2 | 2 |
| Request bytes per trial | 351414 | 351338 |
| Read and input prompts | 11 | 11 |
| Process creation ms | 26105.668 | 26333.0666 |
| Ready ms | 26153.4299 | 26364.6318 |
| Launch through first trial ms | 26186.4372 | 26383.4495 |
| Close ms | 36.0014 | 37.7005 |
| cold ms | 27.87940 | 14.84470 |
| warm median ms | 2.29295 | 1.16920 |
| warm p95 ms | 3.23680 | 1.52830 |
| cold round trip ms | 32.9995 | 18.8104 |
| cold CPU ms | 140.625 | 46.875 |
| cold private | 4780032 | 4313088 |
| cold ws | 25358336 | 25092096 |
| cold peak commit sum | 5603328 | 5128192 |
| cold peak ws sum | 25518080 | 25309184 |
| cold read bytes | 959 | 959 |
| cold write bytes | 171 | 171 |
| cold processes | 2 | 2 |
| cold threads | 8 | 8 |
| cold handles | 232 | 232 |
| warm round trip ms | 213.0261 | 119.279 |
| warm CPU ms | 171.875 | 125 |
| warm private | 4800512 | 4784128 |
| warm ws | 25370624 | 25239552 |
| warm peak commit sum | 5607424 | 5324800 |
| warm peak ws sum | 25845760 | 25812992 |
| warm read bytes | 964 | 964 |
| warm write bytes | 539 | 539 |
| warm processes | 2 | 2 |
| warm threads | 8 | 8 |
| warm handles | 232 | 232 |
| Surviving children | 0 | 0 |

The first in-process trial, warm median and warm p95 were lower, as
were observed CPU times and working sets. Starting the test process
and closing it took longer. Each run has one launch. The extra processes
and variation prevent attributing these differences to the changes.
Memory, read and write counts are bytes. Warm CPU and round trip
cover the entire set of 30 trials. Warm p95 uses nearest rank.

## Checks

[Jobs](barwait-jobs.csv) ran serially with the Windows runner at 10%
CPU and 1,920 MiB aggregate commit, one build worker and one Rust test
thread. The peak was 1,691.9 MiB.

- `rustfmt --edition 2021 --config skip_children=true` covered changed
  Rust sources. `cargo test --locked --manifest-path src-tauri/Cargo.toml --lib --no-fail-fast -- --test-threads=1`
  passed 878 tests initially and 880 after two extra boundary checks.
  Both runs ignored 24 tests. `cargo clippy --locked --manifest-path src-tauri/Cargo.toml --tests -- -D warnings`
  completed cleanly on both builds.
- Tests cover malformed delays, consecutive waits, scope changes,
  unstable labels, changed text, expiry, turn budgets, early evidence,
  cancellation on either side of expiry, stale answers, user input,
  monitor loss, steering and a rotated cancellation token. A wait
  cannot initiate a capture even if a prior read was approved.
- The guarded CPython 3.12.16 controller ran
  `qa/bench_local_visual.py --rust EXE --plan batch --out build/local-plan/postwait.json`.
  The candidate debug host SHA-256 was
  `54A5493D5D7CC7D473C1CD49482394582EA4235FD130F6E08296DDDCD64384E3`.

This Rust-only change used the targeted Windows suite in place of
`scripts/test.sh`. The overlay, Python worker, installer, other scripts,
cross-platform builds, separate executable integration and stress runs
were outside this check. No live provider, real desktop, input, key,
microphone or VM was used. The full performance gate remains open.
The installed version and default routes are unchanged.
