# Checked local plans from the Windows bar

The local visual planner now handles a [subset of run_plan](../../docs/rust-migration.md#checked-plans-on-the-windows-bar)
inside the Rust worker. This only applies to an eligible Windows Act
task on the bar with local visual planning enabled. Drive and Handoff
use their existing selectors. The general Python agent and the
Windows runtime are still required.

## What runs locally

After a user-approved image, the selected local model can propose
several inputs for the same named app. The checked plan accepts exact
visible labels. The model cannot choose row numbers, send code or
substitute a new image. Rust validates all steps before the first
operation. The full OCR view uses the driver's existing `tree` wire
spelling. The text comes from window pixels.

* The [desktop](../../src-tauri/src/native_agent/desktop.rs) binds the
  first local check to the serial number and PNG digest of the frame the
  bar actually sent. A Drive image cannot supply that evidence.
* [Plan validation](../../src-tauri/src/mcp_native/plan/local.rs) uses
  the MCP step grammar, visible line binding, sensitivity checks and
  before/after comparison. A moved, ambiguous or missing target, a
  different window, unchanged pixels or a failed text check stops the
  plan. Text checks require a new occurrence in addition to new pixels.
* [The planner](../../src-tauri/src/native_agent/planner/batch.rs)
  accounts for intermediate reads, inputs and a final image in the
  existing turn and time budgets. During a plan, model calls are blocked.
  Only short receipts enter model history. Local OCR lines, row numbers,
  proposed titles and intermediate images stay out of it.
* [The session](../../src-tauri/src/native_agent/session/batch.rs)
  asks separately before each local read or input. Driver freshness,
  hands-off protection and focus checks still apply. A refusal, loss
  of scope, pause, edit or stop discards the queue. Resuming requires
  a fresh read. No new overlay event or client tool was added.

## Offline comparison

The [test](../../src-tauri/src/native_agent/planner/tests/local_visual.rs)
compares the existing individual-action path with the checked path in
the same Windows debug library test build. Each variant starts one
isolated host, then runs a first trial and 30 warm trials in that host.
The same synthetic image and four mock click targets exercise both
paths. The inputs and approvals are counted as proposals. No window,
provider, consent dialog, OCR engine or driver is used. The benchmark
supplies deterministic OCR output using the real line renderer.

Trial timing includes creating and dropping the planner, preparing
requests, parsing simulated responses and processing local checks.
Preparing the synthetic image buffers is outside the group timer.
The parent includes fixture preparation in each phase's round trip.
Warm p95 uses nearest rank. CPU counters can be coarse. The separate
startup and teardown measurements include libtest. These results
cannot establish real desktop latency, recognition accuracy or model
reliability.

| Metric | [Single actions](barplan-single.failed.json) | [Checked plan](barplan-batch.failed.json) |
|---|---:|---:|
| Process count check | failed | failed |
| Simulated requests | 6 | 3 |
| Requests with a PNG | 5 | 2 |
| Request bytes per trial | 872478 | 351414 |
| Read and input prompts | 9 | 11 |
| Process creation ms | 26171.058 | 26105.668 |
| Ready ms | 26229.9524 | 26153.4299 |
| Launch through first trial ms | 26247.64 | 26186.4372 |
| Close ms | 38.3591 | 36.0014 |
| cold ms | 4.93020 | 27.87940 |
| warm median ms | 2.80910 | 2.29295 |
| warm p95 ms | 6.20910 | 3.23680 |
| cold round trip ms | 17.678 | 32.9995 |
| cold CPU ms | 109.375 | 140.625 |
| cold private | 3809280 | 4780032 |
| cold ws | 22757376 | 25358336 |
| cold peak commit sum | 4681728 | 5603328 |
| cold peak ws sum | 23531520 | 25518080 |
| cold read bytes | 959 | 959 |
| cold write bytes | 169 | 171 |
| cold processes | 2 | 2 |
| cold threads | 8 | 8 |
| cold handles | 232 | 232 |
| warm round trip ms | 443.0694 | 213.0261 |
| warm CPU ms | 359.375 | 171.875 |
| warm private | 3796992 | 4800512 |
| warm ws | 22880256 | 25370624 |
| warm peak commit sum | 4960256 | 5607424 |
| warm peak ws sum | 23932928 | 25845760 |
| warm read bytes | 964 | 964 |
| warm write bytes | 536 | 539 |
| warm processes | 2 | 2 |
| warm threads | 8 | 8 |
| warm handles | 232 | 232 |
| Surviving children | 0 | 0 |

## What the measurements show

**Both runs failed the process check.** The table records diagnostics
only. The first two attempts to time the previous debug host at
`426e460b` saw five processes where three were expected, first with
the environment launcher and then with CPython directly. The first
single-action and batch checks on the new build also failed. There is
no valid independent before/after result across revisions.

The two linked reports compare paths in the same build. The harness,
test host and console were active at sampling. Two additional processes
had already exited. Only the harness remained at the final sample.
There is no confirmed cause for the extra launches. The controller
returned a failure in both cases. It saves diagnostic samples only
when the intended process set can be verified and no further processes
appear. The 500 ms exit allowance for an observed console does not
change the failed result.

Four simulated inputs took three model calls instead of six. The plan
requires two more prompts for the initial local OCR check and the
separate image after verification. The prompt count excludes initial
model access. Warm median time per trial fell about 18%, but the first
trial took longer and both private memory and working set increased.
Warm round trip and CPU cover all 30 trials. Memory and I/O counters
are in bytes. Peak sums add process peaks. The job ledger separately
records a high of 1,589.2 MiB for the Rust unit build and run.

The launch delays, extra processes and regressions prevent using these
figures to approve a default change or installation.

## Validation

All commands ran serially with the [Windows test runner](../../scripts/test_windows.py)
limits of 10% CPU, 1,920 MiB of committed memory and 32 processes,
with one build worker, one Rust test thread, a cooldown and memory
checks between launches. See the [job ledger](barplan-jobs.csv).

* Rustfmt covered the changed modules with external child traversal
  disabled. `cargo test --locked --manifest-path src-tauri/Cargo.toml --lib --no-fail-fast -- --test-threads=1`
  passed 870 and ignored 24 in the final build, including the new manual
  benchmark. The preceding run without that benchmark passed 870 and
  ignored 23. `cargo clippy --locked --manifest-path src-tauri/Cargo.toml --tests -- -D warnings`
  passed on both revisions.
* Six validator tests passed first. The initial planner integration run
  passed ten tests and failed one because synthetic status text was
  tagged as an ordinary line. The test now uses the driver's renderer.
  Tests cover full local read requests, scope, sensitivity, stale answers,
  disposal on interruption, turn budgets and failure to verify a step.
* `python -I -B -c` ran `unittest.main` with the repository and scripts
  directory on the import path for `scripts.tests.test_local_visual_bench` and
  `scripts.tests.test_windows_limits`. All 19 tests passed. Counter tests
  cover extra processes, a lingering console, changed process identity
  and unexpected driver activity.
* With the guarded CPython 3.12.16 interpreter use
  `qa/bench_local_visual.py --rust EXE --plan single --out build/local-plan/single.json`
  and `--plan batch --out build/local-plan/batch.json` separately.
  The Rust host hash was
  `768845EA0D947DDEFFA839B1D8595B615C4EC7298C696225BF62477BFD3153EB`.
  The script refuses to overwrite reports. A failed process check
  produces a diagnostic file ending in `.failed.json` and a nonzero exit.

The POSIX `scripts/test.sh` wrapper was replaced by targeted Windows
checks. The UI, Python agent, installer, other script tests and
cross-platform workflows were outside this change. Executable integration
tests, stress tests and separate ignored benchmarks were omitted to
avoid repeated launches. No live input, actual screenshot, model, API
key, clean VM or installation was used. Release packaging, full MCP
timings and long-duration resource measurements remain pending.
