# Windows local overlay follow-ups

27 December 2026. The previous Rust overlay planner could only accept
a fresh request. For an eligible local follow-up the desktop can now
reuse that task's worker. The new request still needs consent, a new
model budget and a fresh read before input. The previous request and
summary go in a separate untrusted JSON field. The bar requires full
panel review, including for Dry run and Guide. A stale instruction
cannot start another worker. An idle local follow-up without a fresh
valid mode is refused before it can reach a bridge defaulting to Act.
See [routing and limitations](../../docs/rust-migration.md#local-overlay-follow-ups).

## What was measured

[The benchmark](../bench_local_follow_up.py) runs one isolated host
per variant. Each mode creates a session, measures its first request
and then measures 30 more pairs of preparation and Stop. Only the
first Act trial includes process launch in the separate launch metric.
All samples use the same synthetic prior request and quoted summary.
Cold here means first use. System caches and security settings were
left alone. Warm p95 uses the nearest rank.

Python parses the commands and runs the normal Session up to an
offline agent stub receiving the assembled request. It waits there
for Stop. Rust parses commands and runs the input monitor with a
synthetic tick up to the new consent event. No question is approved.
The two endpoints intentionally differ. Neither time includes a
model response, the time a person takes to answer, or UI rendering.

Each sample uses a new synthetic ID to make the Python reference
consume the supplied recap without relying on its own stored summary.
The timings exercise worker dispatch. The separate Rust tests cover
the desktop's requirement for the same local worker and task ID.
The benchmark is not a full conversation through the packaged app.

| Metric | [Python](relay-reference.json) | [First Rust](relay-rust.json) |
| --- | ---: | ---: |
| Create host, ms | 10.3898 | 1,701.4475 |
| Host ready, ms | 1,836.875 | 1,730.8816 |
| Launch through first Act trial, ms | 1,837.8372 | 1,732.7876 |
| Close host, ms | 67.1957 | 28.0287 |
| act first prepare, µs | 655.7 | 1,687.4 |
| act first stop, µs | 93.8 | 4.9 |
| act warm prepare median, µs | 104.85 | 18.1 |
| act warm prepare p95, µs | 320.4 | 22.2 |
| act warm stop median, µs | 50.5 | 1.9 |
| act warm stop p95, µs | 120.4 | 3.5 |
| dry first prepare, µs | 340.6 | 527,637.8 |
| dry first stop, µs | 78 | 4.8 |
| dry warm prepare median, µs | 173.85 | 15.5 |
| dry warm prepare p95, µs | 386.2 | 31.3 |
| dry warm stop median, µs | 84.3 | 1.9 |
| dry warm stop p95, µs | 134.2 | 3.6 |
| guide first prepare, µs | 287.5 | 596.2 |
| guide first stop, µs | 95.9 | 3.4 |
| guide warm prepare median, µs | 156.6 | 15.35 |
| guide warm prepare p95, µs | 955.5 | 19.9 |
| guide warm stop median, µs | 79.15 | 1.9 |
| guide warm stop p95, µs | 161.4 | 2.1 |
| CPU act cold, ms | 234.375 | 31.25 |
| CPU act warm, ms | 15.625 | 15.625 |
| CPU dry cold, ms | 0 | 0 |
| CPU dry warm, ms | 0 | 0 |
| CPU guide cold, ms | 0 | 0 |
| CPU guide warm, ms | 15.625 | 0 |
| Total CPU at last sample, ms | 265.625 | 46.875 |
| Last private bytes | 23,478,272 | 4,083,712 |
| Last working set, bytes | 39,776,256 | 20,086,784 |
| Peak commit sum, bytes | 23,478,272 | 4,124,672 |
| Peak working set sum, bytes | 39,776,256 | 20,406,272 |
| Last threads | 8 | 8 |
| Last handles | 259 | 232 |
| Last processes | 2 | 2 |
| Last read bytes | 3,935,557 | 11,887 |
| Last write bytes | 1,674 | 1,499 |

The first Rust host already had strict recap parsing and new local
consent. The later fixes that refuse stale or invalid mode selections,
require full panel review in previews and avoid redundant model checks
passed the regular suites. The release rebuild for those changes was
stopped by the system memory guard. These times are for the first
candidate only. A new staged app and its before and after measurements
are still pending.

Preparation was faster in all three warm loops and slower in each first
trial. The first Dry trial took 527.638 ms. Its CPU counter did not move
at the available resolution. This result does not identify the source
of the delay. No cache was flushed and no antivirus exclusion was used.
The separate Rust test executable was slower to create. In the app this
worker runs in process. The desktop launch must be measured separately.

CPU fields are process-tree deltas between batch boundaries. The first
batch includes startup. A zero can be below timer resolution. Peak sums
add per-process peak values and can overestimate simultaneous use. Both
hosts exited with no child remaining. Faster warm requests or smaller
worker memory do not offset a slower first request. The no-regression
gate remains open.

## Reproduction and checks

All test and build commands ran serially under the [Windows Job
guard](../../scripts/test_windows.py) with CPU limited to 10%, total
commit limited to 1,920 MiB, one Cargo job and one test thread.
The [job records](relay-jobs.csv) include two failing regression tests
before their fixes and one compile failure from a test closure lifetime.
The first final release test build stopped when total Windows commit
passed the guard threshold. The job itself peaked at 1,155.6 MiB.
No limit was raised. No other applications were closed.

- `python -I -B qa/bench_local_follow_up.py --reference --out build/relay-reference.json`
  used the staged interpreter, the checkout's Python bridge and a
  disposable home with no inherited model credentials.
- Apply `scripts/windows-rustflags.ps1` and run
  `cargo test --release --locked --manifest-path src-tauri/Cargo.toml --lib --config src-tauri/native-release.toml --no-run`.
  Run `python -I -B qa/bench_local_follow_up.py --rust EXE --out OUTPUT`
  with the resulting reviewed library test executable. The first
  host SHA-256 was `684e7a6379d4c8a3e27634d88b81af638e7bf4e88c9ea48e35ae49e843646d1f`.
- `cargo test --locked --manifest-path src-tauri/Cargo.toml --lib --test mcp_mode --test update --test doctor --test voice_setup --no-fail-fast -- --test-threads=1`
  passed 736 library tests and 65 integration tests. Fifteen library tests
  were ignored. The follow-up benchmark runs its ignored case separately.
  `cargo clippy --locked --manifest-path src-tauri/Cargo.toml -- -D warnings`
  passed. These tests also cover the Settings shortcut for Classic with
  an unavailable backend in a stock Windows package. The other profiles
  retain their usual check. That shortcut was not timed separately.
- `npm run typecheck` and `npm run test -- --maxWorkers=1` passed,
  including the panel review test, with 1,355 UI tests.
  `python -B -m unittest discover -s scripts/tests -p 'test_*bench*.py'`
  passed 15 benchmark tests. The [earlier Windows run](visual-package.md)
  covered the unchanged Python bridge and the rest of the build scripts.
  Only affected suites were repeated here to limit process starts.

The Unix wrapper, Linux replay, macOS, live desktop input or capture,
audio devices, provider or key tests, clean VM installation, installer
upgrade and unrelated ignored measurements were not run. This offline
check cannot qualify the feature for default rollout or complete Phase 1.
