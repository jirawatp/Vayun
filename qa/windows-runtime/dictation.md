# Windows Dictation and foreground tasks

A user who enables the microphone and selects Dictation can supply text through
the Windows WebView. The native Drive worker has no audio device. Where the
existing foreground and scripted selectors accept a task, they need only
the resulting text. They receive a disposable worker profile. Saved settings
and the recording preference in the UI remain unchanged.

A pending or active Cloud voice request keeps the old route. The check uses
the same lock as the switch from a request to an active stream. Stopping or
revoking voice clears the reservation. An unselected source, a cloud source,
spoken approvals, Private mode, background input, another task brain and early
start are excluded. Policy and legacy switches still apply. The change does
not opt anyone into a hosted or local planner. It does not replace speech
recognition, Python voice inference or non-Demo Handoff.

## Synthetic comparison

The [Windows job records](quill-jobs.csv) cover the tests, release test build and
paced launches. Each ran alone in a 10% CPU job with at most 1,920 MiB committed,
one Cargo worker and one test thread. The release library test executable SHA-256
was `e4658cc6bfebf357004d102625883012e282924e6d13588b267a6132b4e8b325`.

`qa/bench_ui_demo.py --dictation` ran once with `--reference EXE` and once with
`--rust EXE`, then repeated with `--drive`. The pair shares one compiled host.
There were at least 33 seconds between an exit and the next launch. Each process
used a fresh profile, one first task and two warm tasks. No microphone, WebView,
credentials, desktop driver or real input. The reference checks that the original
selector declines the mic-enabled profile before starting the staged fake Python
bridge. Rust checks the disposable profile and fails if a process is requested.
The test host does not preload either worker before the first request. Preload
selection is covered separately by a Rust test that fails on interpreter discovery.

| Measurement | [Bar Python](quill-bar-reference.json) | [Bar Rust](quill-bar-rust.json) | [Drive Python](quill-drive-reference.json) | [Drive Rust](quill-drive-rust.json) |
| --- | ---: | ---: | ---: | ---: |
| Host process creation, ms | 1047.912 | 14.815 | 9.168 | 11.419 |
| Host ready, ms | 1078.978 | 58.676 | 45.742 | 44.318 |
| Launch to first response, ms | 1585.921 | 59.311 | 603.481 | 44.875 |
| First request to response, ms | 506.940 | 0.631 | 557.736 | 0.553 |
| First request to completion, ms | 4552.285 | 3945.876 | 2670.055 | 2009.640 |
| Warm response, median ms | 2.135 | 0.353 | 4.649 | 0.268 |
| Warm response, worst ms | 2.314 | 0.399 | 5.076 | 0.270 |
| Warm completion, median ms | 3995.466 | 3961.283 | 2122.289 | 2022.412 |
| Warm completion, worst ms | 4002.364 | 3968.140 | 2123.126 | 2025.485 |
| Close, ms | 12.599 | 5.538 | 16.250 | 8.359 |
| CPU through third task, ms | 703.125 | 46.875 | 640.625 | 15.625 |
| Private bytes | 32,346,112 | 3,796,992 | 32,636,928 | 3,497,984 |
| Working set, bytes | 64,421,888 | 19,963,904 | 64,647,168 | 20,037,632 |
| Sum of process peak commit, bytes | 40,386,560 | 3,817,472 | 41,390,080 | 3,825,664 |
| Sum of process peak working sets, bytes | 71,901,184 | 20,172,800 | 72,761,344 | 20,168,704 |
| Handles | 511 | 232 | 511 | 232 |
| Threads | 17 | 9 | 17 | 9 |
| Read bytes | 4,751,791 | 1,431 | 4,709,259 | 12,263 |
| Write bytes | 6,717 | 3,573 | 9,912 | 4,791 |
| Python processes | 1 | 0 | 1 | 0 |

Both variants completed all three tasks with no remaining processes. In the
bar trace each requested two confirmations per task and played four simulated
steps. The bar's existing 984 ms Rust delay differs from Python's 1,000 ms
delay. It can explain the change in warm completion time. The Drive trace
uses 1,000 ms per read for both variants. Each task read twice, refused a
simulated click, paused and resumed once, then finished. No click was allowed.
The worst warm refusal took 39.291 ms on Python and 1.506 ms on Rust. The
worst warm pause and resume took 34.491 ms and 0.570 ms respectively.

The Drive host process took **2.251 ms longer to create** on the Rust run.
It is the same executable, measured before worker selection. The first bar
launch also shows substantial host startup variability. These single cold
samples do not establish a general startup improvement or a regression in
the worker. They remain in the report. Warm results reflect two samples.
Resources are process-tree snapshots after the third task. Sums of per-process
peaks are upper bounds. No GPU or network comparison was made.

This is worker evidence only. It does not measure speech recognition,
the actual Windows driver, an active call, a real MCP client, desktop startup
or the full installed package against the frozen and previous releases.

## Local checks for both changes

- `cargo test --locked --manifest-path src-tauri/Cargo.toml --lib -- --test-threads=1`
  passed 696 tests with 12 ignored after the Dictation change. The earlier
  preview build with `--features portable-demo` passed 697 with 12 ignored.
  `cargo clippy` with `-D warnings` passed for each of these configurations.
- `npm run typecheck`, `npm run test -- --maxWorkers=1` and `npm run build`
  passed after the UI change, including all 1,351 tests in 32 files.
- `python -B -m unittest discover -s scripts/tests` ran 250 tests with 39
  skipped and no failures. The fallback CI selection tests deliberately
  exercise invalid revisions and missing event data.
- The [portable preview report](portable.md) records the packaging tests,
  restricted single-launch checks and resource limits. The two releases
  were tested separately. The portable preview does not use the full app's
  Dictation path.

The full shell runner was not repeated. The Python bridge source was unchanged.
The earlier non-live bridge suite and integration results predate these two
changes. Repeated executable-launch integration tests were left out to respect
the launch limit. No Linux replay or Xvfb, macOS WebKit, CI-only workflow tests,
clean VM, paid calls, user desktop or microphone checks ran in this pass.
