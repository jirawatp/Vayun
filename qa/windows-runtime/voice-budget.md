# Hourly Live Voice budget on Windows

The [session](../../bridge/openskydive_bridge/live_voice.py) still decides
when to speak, contact a provider and stop. The [native implementation](../../native/speech/src/budget.rs)
owns rolling-hour totals, reservations and file compaction. A session
reads both cost estimates in the same snapshot. It uses only timestamps,
a limit and amounts in USD. Idle sessions create no ledger file and
load no DLL. The [checkout implementation](../../bridge/openskydive_bridge/voice_ledger.py)
is excluded from the Windows package.

An independent handle must acquire an exclusive lock before it can
read, check the available balance and write a reservation. Lock waits
have a 100 ms retry budget. The ledger rejects malformed records,
negative costs and non-finite numbers. The file limits are 4 MiB and
65,536 rows. Oversized files prevent further reservations. A failed
write of an already incurred cost leaves that charge in the current
session only. Other processes cannot see an unpersisted charge. A
reservation must be written successfully before it grants credit.
Previously installed versions without locking do not provide this
concurrency guarantee.

## Synthetic comparison

The runner (`qa/bench_voice_budget.py`) uses the staged interpreter
and an empty temporary profile. It compares the embedded Python
ledger from `acd64f9d` with the new Windows adapter and release DLL.
Each version starts one worker. The ready signal follows imports.
The first memory trial includes the first use of the ledger and
any DLL loading. The disk and reserve trials follow in the same
worker. Thirty warm repetitions follow without a restart.

The memory trial checks a private budget, cap equality and expiration.
The disk trial appends charges, reopens the ledger and crosses the
hour boundary. The reservation trial uses two handles and a third
reader after a simulated restart. Their clocks are injected, including
a wall clock that moves backwards. The runner compares all 23 results
and their fingerprints on every pass. The concurrency checks run in
separate tests with real threads and temporary files.

Individual timers cover a whole sequence, including construction
and reopening. They exclude checking the result and deleting the
file. Phase wall time includes those checks and IPC. CPU time for
the cold phase includes startup. Warm CPU and wall time cover all 30
passes. The p95 uses nearest rank. Working set (ws), committed private
memory and cumulative I/O are bytes. Peak sums add the peaks of the
worker and its console. There is only one launch per version. Startup
and tail measurements are sensitive to host conditions.

| Metric | [Before](voice-budget-before.json) | [After](voice-budget-after.json) |
|---|---:|---:|
| Start worker ms | 12.0809 | 48.3666 |
| Ready ms | 1456.4199 | 2964.8215 |
| Launch through first trial ms | 1462.8278 | 3369.041 |
| Close ms | 49.475 | 42.9439 |
| cold memory ms | 0.07150 | 400.39720 |
| cold disk ms | 2.75900 | 1.52300 |
| cold reserve ms | 2.88660 | 1.47160 |
| cold wall ms | 6.3096 | 404.1079 |
| cold cpu ms | 218.75 | 375 |
| cold private | 23523328 | 24002560 |
| cold ws | 39301120 | 39350272 |
| cold peak commit sum | 29687808 | 29843456 |
| cold peak ws sum | 44838912 | 44945408 |
| cold read bytes | 3200862 | 3264093 |
| cold write bytes | 675 | 643 |
| cold threads | 7 | 7 |
| cold handles | 249 | 249 |
| cold processes | 2 | 2 |
| warm memory median ms | 0.04635 | 0.04720 |
| warm memory p95 ms | 0.07830 | 0.06900 |
| warm disk median ms | 2.57300 | 1.21940 |
| warm disk p95 ms | 4.04760 | 126.15870 |
| warm reserve median ms | 3.04430 | 1.44670 |
| warm reserve p95 ms | 523.51030 | 1.91400 |
| warm wall ms | 1768.3645 | 744.7917 |
| warm cpu ms | 187.5 | 93.75 |
| warm private | 23523328 | 24002560 |
| warm ws | 39301120 | 39354368 |
| warm peak commit sum | 29687808 | 29843456 |
| warm peak ws sum | 44838912 | 44945408 |
| warm read bytes | 3260057 | 3312308 |
| warm write bytes | 11022 | 9909 |
| warm threads | 7 | 7 |
| warm handles | 249 | 249 |
| warm processes | 2 | 2 |
| Surviving children | 0 | 0 |

**Installation remains on hold.** Outcomes and fingerprints
matched in all 31 passes. There were no surviving child processes.
Warm median disk time fell 52.6% and reservation time fell 52.5%.
Warm CPU fell from 187.5 to 93.75 ms. The in-memory median rose by
0.85 µs and disk p95 rose from 4.05 to 126.16 ms. Both runs had
individual disk operations over 500 ms. The cause was not measured.

Launch through the first trial grew from 1.46 to 3.37 seconds, with
about 1.51 seconds of that difference preceding first use of the DLL.
The first in-memory sequence grew from 0.072 to 400.397 ms. Cold CPU
grew by 156.25 ms. Both private memory snapshots increased by 468 KiB.
The comparison includes imports and the adapter. It does not isolate
the file parser or show how fast an actual voice turn would feel.
Do not infer a cause or a repeatable startup cost from these two launches.

## Files on disk

The [staged total](voice-budget-size.json) is 505,272,291 bytes.
It grew by 147,241 bytes relative to the [previous staged total](speech-layout-size.json)
and is 8,172,278 bytes smaller than the installed `07b38d43` files.
The speech DLL grew by 150,528 bytes to 475,136 bytes. The 98
first-party Python files shrank by 3,287 bytes to 1,604,341 bytes.
All 98 staged files matched their manifest inputs. The existing
runtime and detached speech libraries are unchanged. The new Rust
dependencies have the same versions as the app's dependency graph.

| Staged file | SHA-256 |
|---|---|
| Desktop | `5DE3B25DB2FA9702CD43AEDF62924BFAE684E059E9768028D0D390F7875EA9B2` |
| Rust speech DLL | `4BBD0D9EFCD4915A1BA34C5F1CD11DB4D5A40D9C09127A1DF347E7330F566DCA` |

## Checks and scope

The [resource log](voice-budget-jobs.csv) records the Windows Job Object
limits of 10% CPU, 1,920 MiB aggregate committed memory and 32 processes.
Runs used serial scheduling with a single Cargo worker, one test
thread, headroom checks and a delay between jobs. All measurements
used synthetic data. The installed application was left in place.

- In `native/speech`, `cargo generate-lockfile --offline`, `cargo fmt`,
  `cargo test --locked --lib -- --test-threads=1 --include-ignored --skip sherpa::tests::pinned_models_can_process_synthetic_silence_and_restart`,
  `cargo clippy --locked --tests -- -D warnings` and
  `cargo build --locked --release` passed. Tests passed 54, including
  12 ledger and ABI cases. The one filtered case needs speech models.
- The Python unittest suites for Windows speech preparation, runtime
  bundling, package comparison, runtime probe benchmarking, Windows
  driver preparation and job limits passed all 82 tests.
- `qa/check_voice_sessions.py --checkout` exercised 32 modules. 1,158
  passed and two Silero tests skipped with local models unavailable
  to the isolated test process.
- `scripts/build-windows-app.ps1 -WithRuntime -NativeDrive` used the
  existing private runtime and the pinned speech libraries.
- The isolated development interpreter ran
  `-I -B qa/bench_voice_budget.py reference --out build/voice-budget/before.json`
  before staging and `-I -B qa/bench_voice_budget.py rust --out build/voice-budget/after.json`
  afterward.
- The staged interpreter ran `-I -B -S qa/check_native_speech.py`
  with no installed models exposed. It verified lazy loading, limits,
  failed and closed handles, pinned exports, audio edges, overrides,
  teardown and the guard for a missing model.
- `qa/check_voice_sessions.py` ran 31 offline modules with the release
  adapters. The 1,149 tests passed.
- The staged `-B -s scripts/check_runtime.py` with the screen stream
  check enabled and `qa/compare_windows_runtime.py` both passed.

The full `scripts/test.sh` assumes a POSIX virtual environment.
This Windows run targeted the changed speech library, sessions and
packaging. It did not repeat TypeScript, Vitest or Tauri core tests
and Clippy for unchanged code. The separate MCP mode, update,
doctor, unrelated bridge and scripts suites and stress runs were
excluded to keep executable launches spaced and avoid interacting
with the desktop. Linux Xvfb replay needs Linux. Live providers,
downloaded model tests, microphone, real input, fresh runtime download,
clean VM, NSIS installation and mixed-version operation were outside
the offline staged check. The installer cleanup is unverified.
