# Rust MCP phase measurements on Windows

The paired run compares `4f75544b` (profiling added to `4675b563`) with
`5f73493e` (client and hub changes). Both executables are optimized
`mcp-profiler` builds. The executable hashes in [paired.json](paired.json)
also identify the builds used in the two single-client probes. The desktop
installation and the user's Codex MCP configuration were left alone.

## Reproduction

Build each revision separately on Windows with `scripts/build-windows-mcp.ps1 -Profiler` inside the job guard. The current wrapper for this is
`bridge\.venv\Scripts\python.exe scripts/test_windows.py profiler-build`.
Save the resulting `src-tauri/target/release/vayun-mcp.exe` under a separate
name in `build/` after each build. The two Rust revisions predate the wrapper
so use the current runner for both. The normal build omits the feature.
The earlier run used a single Cargo job and the same guard for both builds.

With the two local builds in place, run only the following diagnostic from
the repository root. It takes about five minutes. Avoid simultaneous builds
and other benchmark jobs. The client processes use isolated temporary homes,
synthetic credentials and a local fake app. They never use real input,
screenshots, models or the installed app.

```powershell
bridge\.venv\Scripts\python.exe scripts/test_windows.py calls --instrumented --prior build\sp-before.exe --candidate build\sp-after.exe
```

The runner writes `build/mcp-instrumented.json`. It verifies client counts,
every login, the task identity and stop result, phase counts, the actual
intervals after discovery, and the absence of leftover processes. It fails
on a missing profile. The interval starts after initialization, so a slow
process launch cannot consume the next client's wait. The operating system
and third-party services have separate resource accounting.

[summary.csv](summary.csv) is derived from the archived pair with
`python -I -B qa/summarize_mcp_profile.py`. This step reads numbers only.
All pairs use nearest-rank p95. For a single cold observation or four cold
observations this column is just the maximum. Do not infer a population p95.
The original performance check still requires the full release workload.

## Reading the measurements

* `startup` covers process creation, protocol initialization and discovery.
  `first` is the first status request, including authentication. The combined
  duration is the sum of those two intervals for each individual launch.
  First calls are never pooled with later reconnects.
* Each suite reconnects 96 times per version without restarting processes.
  For each client, the first `SOCKET` sample belongs to process initialization.
  Later socket creation is included in `OPEN_TOTAL`. The latter also covers
  file access, TCP, login and the complete greeting. `HELLO_JSON` is inside
  `HELLO`. These times overlap and their percentiles cannot be added.
* `warm_status` covers only requests over an authenticated connection.
  Each suite has 24 batches of 30 such calls following 250 ms idle. In
  Handoff, the four clients alternate as task owner. Each batch has eight
  starts with a confirmed stop after each one. `first_in_batch` and `next`
  partition the 192 starts. `WAIT_ACCEPT` starts after the task write and
  includes dispatch, app response time, transport and parsing.
* Rust retains the first 256 samples of each phase per client and also
  reports the full count. `CLIENT_JSON`, `PROGRESS` and `STATUS` can overflow
  this sample window. They include attempted parses or responses to multiple
  methods. Only complete phases enter the CSV. Profiled shutdown includes
  flushing the diagnostic record and is unsuitable for a release close gate.
* [before-probe.json](before-probe.json) and [after-probe.json](after-probe.json)
  are separate single-client Handoff probes taken on either side of the
  optimization. Each has 96 reconnects and 12 batches of eight starts.
  These are exploratory runs, excluded from the paired numbers.
* [before-hub.json](before-hub.json) and [after-hub.json](after-hub.json)
  use the manual Rust test `remote::tests::local_hub_timings` in an unoptimized
  test build on both sides. The test establishes 96 authenticated connections
  and starts eight dry tasks on every fourth one. A synthetic callback sends
  a progress event and acceptance over the actual Rust hub. No stdio, UI,
  broadcast fan-out or model is involved. The pre-change test was added on
  top of the original hub and run before its implementation changed.

The probe data also records total phase counts. In the main Handoff pair,
the four clients took the general `APP_JSON` path 48 times each before the
change and zero times afterward. All 192 acceptances still completed.
The paired [measurements and limitations](../../docs/performance.md#mcp-timings-inside-rust)
cover both improvements and increases. The [job log](jobs.csv) includes an
expected failure for `sp-hub-before`. The test for TCP_NODELAY was red on
the original code. The timing test still completed. The initial local log
extractor also matched the test name and was corrected to read the uppercase
record from that same run.

## Uninstrumented check

With a normal, reviewed native build in `src-tauri/target/release/`,
`bridge\.venv\Scripts\python.exe scripts/test_windows.py release-sample`
runs the existing Drive and Handoff trials once each. The same scheduler
paces all eight launches across the two scenarios. The wait is outside the
startup timer. It checks operation results including shutdown during an
unanswered request. [release.json](release.json) records this check separately,
with no profiling hooks. A single trial does not meet the historical
multi-round requirements and is excluded from the paired summary.

Use `python -I -B qa/summarize_mcp_profile.py --targets` to regenerate
[targets.csv](targets.csv). Each limit is recomputed from the 24 archived
reference rounds. The final column counts individual observations above
that historical limit. It is descriptive only. The original comparison
still requires the full set of fresh-process samples. One of four Handoff
first calls and the first of eight starts were over their respective limits.
The normal launcher grew from 2,961,920 to 2,963,456 bytes.

## Checks

These are the Windows equivalents of the suites in `scripts/test.sh`.
All ran serially in the Windows job with CPU capped at 10% and aggregate
commit at 1,920 MiB. The highest measured job peak was 1,480.8 MiB.
Only the manual loopback regression test failed before the change.
No antivirus settings changed.

| Command or suite | Result |
| --- | --- |
| `scripts/build-windows-mcp.ps1 -Profiler` before and after, then the normal script | Three successful builds and Windows binary path checks |
| `cargo test --locked --manifest-path src-tauri/Cargo.toml --lib local_hub_ -- --include-ignored --nocapture --test-threads=1` | One timing test completed on each side. The socket regression went from failing to passing |
| `rustfmt --check --edition 2021` on the native MCP module and launcher entry points | Passed |
| `cargo test --locked --manifest-path src-tauri/Cargo.toml --lib --test mcp_mode --test update --test doctor --no-fail-fast -- --test-threads=1` | 489 passed by default, 568 with `--features mcp-launcher`, 569 with `--features mcp-profiler`. Three ignored in each configuration |
| `cargo clippy --locked --manifest-path src-tauri/Cargo.toml -- -D warnings` | Passed for all three configurations |
| `npm.cmd run typecheck` and `npm.cmd run test -- --maxWorkers=1` | Passed, 1,341 tests across 31 files |
| `python -B -m unittest discover -s scripts/tests` | 223 total, 39 skipped, 184 passed |
| `python -B -m pytest -q -m 'not live' bridge/tests` | 5,856 passed, 204 skipped, 3 deselected, 3 expected failures, 2,792 warnings |
| `python -B -m unittest scripts.tests.test_mcp_calls scripts.tests.test_windows_limits` | 21 passed in the final check |

The ignored Rust tests were the manual timing test (run separately) and
the two tests requiring real audio devices or a live model. The script
and bridge suites retain their platform, optional dependency and fixture
skips. Live tests, real desktop input, real credentials, installers and
cross-platform builds were outside this diagnostic. The repeated-launch
Windows integration and full paired Drive, Handoff and Decision benchmarks
were omitted to avoid bursts of process creation. No release decision was
made from the limited sample.
