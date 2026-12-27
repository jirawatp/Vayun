# Windows text-only local Dry run

27 December 2026. The [Windows bar](../../docs/rust-migration.md#local-dry-run-on-windows)
can request up to 16 proposed steps at once from a built-in local
provider. This worker has no desktop access. The previous opt-in caption
preview continues to stop at its first proposed input.

## Workload

The [runner](../bench_dry_plan.py) used one new host per column, one
first trial, then 30 trials on the same host. Each trial starts a Dry run,
previews three steps, selects Dry again, follows up with the prior request
and summary, previews the same steps, and stops a third pending task.
Timings exclude a real model, user response time, UI rendering and network
traffic. The synthetic steps represent a click, Tab and typing. The checks
reject disclosure of the sample typed text, any missing step, a wrong
recap, an unexpected process or a surviving worker.

- The reference uses the packaged Windows interpreter and unchanged
  Python Session at `70d66009`. An offline agent proposes three operations.
  The normal Dry authorizer refuses all of them. Stop cancels an awaiting
  coroutine.
- The Rust hosts use the real planner and a test-only response function.
  They include the prompt and its synthetic reply, request construction,
  validation and event generation. Stop revokes a pending prompt before
  any model request. These are different cancellation states. Stop latency
  cannot predict a network cancellation. The separate interruption
  tests also discard a response during Pause and a Thai correction.
- Each sample includes parsing and task dispatch. Warm p95 is nearest rank.
  Wall time includes the control pipe and assertions. Cold CPU includes
  launch. Warm CPU covers all 30 trials. Snapshot byte counts, I/O,
  threads and handles include the console helper. Peak sums are per-process
  peaks. Logs and JSON measurements stay in the development checkout.
  Caches and system security settings were unchanged.

| Metric | [Python](dry-python.json) | [Rust debug](dry-debug.json) | [Rust release](dry-release.json) |
|---|---:|---:|---:|
| process create ms | 9.4954 | 19.8292 | 1539.1822 |
| ready ms | 1919.5554 | 64.4305 | 1569.3766 |
| launch through first trial ms | 1924.5090 | 99.8951 | 1576.7195 |
| close ms | 57.2901 | 545.8437 | 32.5823 |
| start first µs | 2599.20 | 33093.50 | 6879.10 |
| start warm median µs | 671.35 | 817.55 | 80.50 |
| start warm p95 µs | 1234.10 | 2177.70 | 155.50 |
| follow first µs | 1298.40 | 1256.10 | 119.90 |
| follow warm median µs | 685.60 | 862.65 | 89.25 |
| follow warm p95 µs | 1187.80 | 2168.70 | 140.80 |
| stop first µs | 111.40 | 16.40 | 2.20 |
| stop warm median µs | 54.25 | 15.40 | 1.80 |
| stop warm p95 µs | 81.70 | 20.50 | 3.00 |
| cold wall ms | 4.9467 | 35.4592 | 7.3389 |
| cold cpu ms | 328.125 | 46.875 | 62.5 |
| cold private | 24141824 | 5713920 | 5271552 |
| cold ws | 40816640 | 26574848 | 22638592 |
| cold peak ws sum | 41332736 | 26574848 | 22937600 |
| cold peak commit sum | 24674304 | 6860800 | 7213056 |
| cold read bytes | 4195319 | 515 | 43102 |
| cold write bytes | 114 | 129 | 126 |
| cold processes | 2 | 2 | 2 |
| cold threads | 8 | 8 | 8 |
| cold handles | 259 | 232 | 232 |
| cold python | 1 | 0 | 0 |
| warm wall ms | 578.5718 | 598.4881 | 8.3862 |
| warm cpu ms | 62.5 | 78.125 | 15.625 |
| warm private | 24141824 | 5713920 | 5586944 |
| warm ws | 40914944 | 26619904 | 22695936 |
| warm peak ws sum | 41332736 | 26619904 | 22937600 |
| warm peak commit sum | 24674304 | 6860800 | 7213056 |
| warm read bytes | 4195324 | 520 | 43107 |
| warm write bytes | 798 | 821 | 729 |
| warm processes | 2 | 2 | 2 |
| warm threads | 8 | 8 | 8 |
| warm handles | 259 | 232 | 232 |
| warm python | 1 | 0 | 0 |
| leftover processes | 0 | 0 | 0 |

## Reading the results

**Installation remains on hold.** The release worker reached its first
complete trial 347.79 ms sooner than the Python reference. Creating its
process took 1,539.18 ms against 9.50 ms, and the first start after the
worker was ready took 6.8791 ms against 2.5992 ms. The cold trial took
longer and wrote 12 more bytes. A single process launch cannot separate
file caching, security software, scheduling and initialization costs.
The debug host also regressed on warm start, follow-up and shutdown.

In the optimized host, warm median start and follow-up took 80.50 and
89.25 µs. The Python samples took 671.35 and 685.60 µs. The two Rust
process snapshots contained no Python process. Sampled private bytes at
the end were 5,586,944 in release and 24,141,824 in Python. The release
host gained 315,392 private bytes between snapshots. The test cannot
establish memory stability or explain this increase. Cold CPU covers a
different test host for each implementation. Windows CPU accounting,
the job cap and the pipe affect these short operations, including the
large difference in warm wall time. These figures do not predict total
application or model latency.

## Application package

[Windows sizes](dry-size.json) are uncompressed bytes. The staged app
and its resources total 513,055,313. This is 68,608 above the
[immediately preceding build](split-size.json), and 389,256 below
the installed reference. All of the increase since the previous build
is in `vayun.exe`. That executable is 14,121,984 bytes and its SHA-256 is
`97c0573cf5c3e9a0fec81e73da155d855f2d55f59505fc9ff8e22c7d68221ae5`.
The 99 first-party Python modules still occupy 1,635,519 bytes. The
runtime directory includes third-party packages and native libraries.
Its size of 490,331,857 bytes is unchanged. This task no longer needs
a Python process for eligible Dry runs, but the full package still
requires the interpreter. The Windows stream check enumerated displays
with the existing helper. No screenshot was taken.

## Reproduction and coverage

Use the Windows job guard in `scripts/test_windows.py` with a 10% hard
CPU cap and 1,920 MiB aggregate commit limit. Use one build worker and
one test thread. The [ledger](dry-jobs.csv) includes the initial failing
test. Each executable run was separate, with a cooldown and two memory
checks between groups. No installer, user desktop, live input, microphone,
real model, API key or external endpoint was used for these checks.

1. `python -I -B qa/bench_dry_plan.py --reference --out build/dry-plan-before.json`
   completed all 31 trials. The Rust hosts each ran the same script with
   `--rust EXE` instead of `--reference` and a new output file.
2. The initial focused test run passed five tests and failed one. A pause
   before the first request had consumed the whole planner budget. The
   regression test now requires a subsequent freshly authorized request
   to remain possible. A separate bar test refuses transfer of a declined
   request to Python on a new task ID or unsupported follow-up.
3. `cargo test --locked --manifest-path src-tauri/Cargo.toml --lib --no-fail-fast -- --test-threads=1`
   passed 854 tests and ignored 23. The isolated benchmark is one of the
   ignored tests, run separately. `cargo clippy --locked --manifest-path src-tauri/Cargo.toml --tests -- -D warnings`
   passed. Debug info was off in the test and dev profiles.
4. `scripts/build-windows-app.ps1 -WithRuntime -NativeDrive` completed
   the TypeScript, Vite, Rust release, Windows driver and binary path
   checks. The 99 staged source hashes and the vision DLL matched.
   `scripts/check_runtime.py` used the staged interpreter with the
   Windows stream check enabled and optional locate disabled.
   `qa/compare_windows_runtime.py` checked uncompressed sizes.
5. The optimized test host used the path remapping in
   `scripts/windows-rustflags.ps1` and
   `cargo test --release --locked --manifest-path src-tauri/Cargo.toml --lib --config src-tauri/native-release.toml --no-run`.
   Run only `native_agent::tests::dry_plan_benchmark` through the
   isolated script. The host rejects normal desktop environments.
6. The measured binaries predate the restoration of unrelated formatting
   in `app.rs`. Formatting a copy of the three-call-site patch with
   the same rustfmt settings produced identical source to the measured
   version. The final library tests and Clippy ran again on the smaller
   diff. The hash above refers to the measured build.

The POSIX suite wrapper and Linux Xvfb were outside this Windows run.
Vitest, bridge pytest, script unittest discovery and workflow checks
were not repeated for unchanged UI, bridge, packaging and CI sources.
The MCP, update, doctor and voice setup executable suites and unrelated
ignored tests were omitted to limit process launches and avoid live
devices or services. There was no full installer, clean VM, long-running
memory test, GPU measurement, reconnect trial or real-provider check.
The release gates still require repeated end-to-end comparisons against
both accepted references. The local runs do not authorize installation.
