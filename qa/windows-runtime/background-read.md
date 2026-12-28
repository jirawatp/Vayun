# Background application reads on Windows

[Python reference](background-read-before.json) and [Rust candidate](background-read-after.json)
each handled 31 attempts to use an unqualified global click in one Drive.
All 31 must be rejected before any input, capture or question. The
reference runs the Python Session and Gate with an inert device. Rust
runs its Engine and input monitor with a test input counter. The
benchmark includes pipe handling and Python's stdin polling.

This measures the refusal path only. It does not show the latency or
accuracy of window selection, image capture, recognition or clicking.
The Rust profile has no input channel. No background input support has
been promoted to the default.

Use `python -I -B qa/bench_background_drive.py --reference --out BEFORE.json`
and `python -I -B qa/bench_background_drive.py --rust HOST --out AFTER.json`.

**Process count failed. These numbers are diagnostic.** The launcher
requested one test host. The Windows job recorded five processes rather
than the three expected for controller, test host and console. Two had
exited before the cold sample. Only the controller remained after
shutdown. The resource counters in the table describe sampled processes,
so they omit the cost of the two early exits. Process creation time
includes the delay. No cause has been established. This trace cannot
qualify an installation.

| Metric | Before | After |
|---|---:|---:|
| Process creation (ms) | 9.344 | 25930.406 |
| Ready (ms) | 2144.285 | 25958.77 |
| Launch through first trial (ms) | 2173.542 | 25959.231 |
| Drive begin (ms) | 11.43 | 0.201 |
| Cold refusal (ms) | 17.659 | 0.139 |
| Warm refusal median (ms) | 15.846 | 0.07 |
| Warm refusal p95 (ms) | 25.295 | 0.126 |
| Warm batch (ms) | 645.418 | 3.017 |
| Finish (ms) | 6.367 | 1.913 |
| Close (ms) | 51.885 | 32.651 |
| cold CPU (ms) | 328.125 | 31.25 |
| cold private (MiB) | 26.453 | 3.188 |
| cold working set (MiB) | 41.848 | 17.848 |
| cold peak commit sum (MiB) | 33.523 | 3.234 |
| cold peak working set sum (MiB) | 49.234 | 17.848 |
| warm CPU (ms) | 0 | 0 |
| warm private (MiB) | 26.453 | 3.188 |
| warm working set (MiB) | 41.848 | 17.848 |
| warm peak commit sum (MiB) | 33.523 | 3.234 |
| warm peak working set sum (MiB) | 49.234 | 17.848 |
| Warm processes | 2 | 2 |
| Warm python | 1 | 0 |
| Warm handles | 265 | 232 |
| Warm threads | 8 | 8 |
| Warm read bytes | 4809504 | 4340 |
| Warm write bytes | 8018 | 6547 |
| Surviving children | 0 | 0 |

The Rust engine denied all 31 clicks. Its warm median was lower, but the
launch took almost 26 seconds. During this launch Windows showed two
processes with the same library-test filename. The test passed no path
to a real desktop backend. Additional tests with an actual application
remain necessary to qualify capture and approval.

## Scope and reproducibility

Use Windows with `scripts/test_windows.py` Job Object containment before
starting any child process. Run the commands one at a time with one
Cargo worker and one test thread. Allow at least 30 seconds between
benchmark hosts. This review used the checkout interpreter in isolated
mode with bytecode disabled. No user configuration, microphone, real
model, client connection, input or screen content was used.

For the candidate, set the path remapping flags from
`scripts/windows-rustflags.ps1` and build the library test executable with
`cargo test --release --config src-tauri/native-release.toml --locked --manifest-path src-tauri/Cargo.toml --lib --no-run --message-format=json-render-diagnostics`.
Use the one `vayun_lib` test executable reported by Cargo as HOST.
The reference uses the existing Python implementation and not a second
copy of that Rust executable. Each report comes from one cold host
and thirty warm trials. Timings include process creation where indicated.
The reference and candidate hosts differ. A single process launch cannot
predict the installed desktop startup time. Process CPU deltas can round
to zero and peak sums combine maxima that may occur at different times.

See [the shared verification record](background-read.md#checks-and-resource-limits).
All runtime and installation gates remain in force.

## Checks and resource limits

The [job log](background-read-jobs.csv) records the Windows job
at exit, including failed attempts. CPU was capped at 10% with a
1,920 MiB job commit limit and 32 process limit. One early incremental
debug compile reached the job limit and failed in LLVM. The next run
with incremental compilation disabled passed 902 tests but failed a new
Dictation test that expected the wrong sequence of progress events.
The test now checks the observed sequence and the actual proposal.
No production check was relaxed. There was no concurrent test or build.

- `cargo test --locked --manifest-path src-tauri/Cargo.toml --lib --no-fail-fast -- --test-threads=1`
  passed 903 tests with 26 ignored before MCP Dry Handoff.
- `cargo clippy --locked --manifest-path src-tauri/Cargo.toml --tests -- -D warnings`
  passed both before and after adding MCP Dry Handoff.
- The final release host with `--test-threads=1` passed 910 tests with
  27 ignored. The three benchmark hosts are separate, explicitly selected
  ignored tests using that same binary. SHA-256
  `F88E25E0F0CCE6E0877702A7F360A0094EA57205BC0BA15872CC361158810765`.
- [Dictation](dictated-dry.md) and [MCP Dry Handoff](dry-handoff.md)
  share this host. The Python Handoff reference ran in the
  `t2s-validation` job after the unrelated speech checks.
  For the first release background measurement the job counters were
  (total 5, active 3, terminated 0, console 1). The test stopped without
  a report. The collector now retains a diagnostic when all unexpected
  starts ended before the cold sample, the expected live tree is intact,
  no more launches occur, and only the controller survives at close.
  Its exit code remains nonzero. Four synthetic tests of the count
  checker passed (`scripts.tests.test_launch_audit`).

The POSIX `scripts/test.sh` entry point, Linux graphical tests and macOS
WebKit tests were not used on Windows. Only the scoped Rust library,
lint, speech, runtime and benchmark checks ran. Broad multi-executable
integration and stress tests were deferred to avoid process bursts.
The full Python and scripts suites and unrelated frontend tests were
not run in this targeted pass. No live desktop, C# driver, real audio,
cloud or model call, installed build, installer or clean VM was tested.
These traces are development comparisons. Full baseline and clean-machine
qualification are still outstanding.
