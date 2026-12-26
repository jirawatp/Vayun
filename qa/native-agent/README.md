# Windows Agent and Desktop Driver · 26 December 2026

## Scope

The installed Windows build is `96c6b044`. Its stdio MCP server runs in Rust,
and the standard desktop backend starts Python on demand. The candidate is a
separate optimized build of `dfe2bb4b` with the [native preview](../../docs/rust-migration.md#windows-foreground-agent-preview).
The desktop installation and Codex configuration were left on the first build.

| Local artifact | SHA-256 |
| --- | --- |
| Rollback installer for `3138bb70` | `4100f9db3d545dc82184feec989d8c04d7d52dd18b6e215b8141845bfb701b62` |
| Installed NSIS package | `914d2ce6265a18e9fe2489df5c0ee22b15ccdbef933ff733d27c46d1005a1790` |
| Installed Vayun | `ffea96d607308f27e84df42a88c047447a460b9a2f173a1696a529b3935a1dbb` |
| Candidate Vayun | `acd965d2e51319ba367b38e4d6663c2d04fbd702dec62dcb6532d72caacf4e42` |

NSIS changed only its three bundle marker bytes in the original executable.
The pre-install client reported idle. The installer completed with exit code 0.
All 108 installed bridge modules matched and all seven retired modules
were absent. Hashes for settings, the Lumi sprite sheet and Codex configuration
were unchanged. The reopened app passed the installed runtime probe. A new
stdio client using the configured Codex executable and arguments enumerated
all seven Drive tools and authenticated with idle status. A previously closed
client transport does not reconnect just because the application reopened.

## Method

- Each cold sample starts one process. No cache flush, antivirus exclusion,
  background input, model request or screen capture. Cold timing includes
  executable loading and any Windows scanning at the time. A single sample
  cannot establish a typical launch time. Runs are serialized and launches
  of each benchmark executable are spaced at least 30 seconds apart.
- [Agent](../bench_native_agent.py) uses the staged interpreter with checkout
  bridge code or the release executable's synthetic stdio entry point. The
  first task and eight warm tasks each complete four scripted steps with
  two synthetic confirmation round trips. Each result checks the event order,
  titles, number of steps and summary. The same process also runs a simulated
  Drive sequence to check handover. It never exercises model inference.
- The independent Drive trial uses `--cold-drive`. Time to first read includes
  launch, task start and the first simulated step result. Thirty subsequent
  reads use the same connection. These figures measure the bridge and event
  loop. They do not measure the native screenshot or input pipeline.
- [Driver](../bench_driver_pipe.py) compares the Python SDK connection and
  Rust adapter with the same staged Windows driver. Both negotiate protocol
  6 with global input **disabled**. Cold ends at the ready handshake. One
  empty read transaction precedes 30 timed pairs of begin/finish. No window
  query, inspection, capture or execute request is possible through this probe.
  The first Python probe rejected the process count and produced no measurement.
  The updated sampler counts the extra driver process and all console hosts.
  Each adapter starts the driver once. The first read excludes cold startup.
- Timings are wall-clock milliseconds. Warm percentiles use the nearest rank.
  Memory samples sum private bytes and working sets of the measured process
  tree after each phase. Working sets can include shared pages. Windows process
  CPU times have coarse resolution, so a zero delta is below the observed
  granularity. Short-lived peak allocations may be missed. The enclosing
  [job log](jobs.csv) includes the runner and records the peak committed
  memory for each build, test or measurement separately.

## Results

Cold times end at the first four-step completion, first simulated read
or successful handshake respectively. Close measures adapter EOF to exit.
The [Python](python.json) and [Rust](rust.json) records include individual
samples, process counters and post-exit checks.

| Path | Adapter | Cold ms | Warm median ms | Warm p95 ms | Close ms |
| --- | --- | ---: | ---: | ---: | ---: |
| Agent | Python | 841.808 | 49.135 | 53.959 | 64.844 |
| Agent | Rust | 2969.821 | 0.518 | 0.686 | 5.478 |
| Drive | Python | 288.912 | 16.393 | 19.933 | 30.712 |
| Drive | Rust | 80.359 | 0.184 | 0.258 | 4.389 |
| Driver | Python | 814.032 | 1.212 | 1.679 | 104.305 |
| Driver | Rust | 395.995 | 0.677 | 0.812 | 8.166 |

Warm CPU is the total for the eight scripted tasks or thirty reads. Cold
driver CPU ends at ready, before its first empty transaction. Handles and
processes include console hosts. Private memory and working set are in MiB.

| Path | Adapter | Cold CPU ms | Warm CPU ms | Cold private | Warm private | Warm working set | Handles | Processes |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| Agent | Python | 265.625 | 15.625 | 24.63 | 24.63 | 40.85 | 269 | 2 |
| Agent | Rust | 15.625 | 0.000 | 2.16 | 2.16 | 10.39 | 132 | 1 |
| Drive | Python | 234.375 | 31.250 | 24.54 | 24.54 | 40.70 | 269 | 2 |
| Drive | Rust | 62.500 | 0.000 | 2.17 | 2.17 | 10.15 | 132 | 1 |
| Driver | Python | 906.250 | 125.000 | 78.00 | 81.51 | 127.94 | 1147 | 6 |
| Driver | Rust | 453.125 | 62.500 | 54.11 | 57.57 | 95.25 | 1026 | 5 |

### Follow-up on the first launch

The first Rust Agent run took **2,969.82 ms**, compared with **841.81 ms**
for Python. Rust recorded 15.625 ms of process CPU before the cold snapshot.
This gap does not identify the source of the wait. There is no antivirus trace
and no claim that antivirus caused the delay.

A second pair of fresh processes ran later against the same files, after
both executables had already run. These samples are recorded as `repeat` in
the raw reports. They do not replace the initial result.

| Agent repeat | First response ms | First task ms | Eight warm tasks median ms | Warm p95 ms |
| --- | ---: | ---: | ---: | ---: |
| Python | 262.296 | 302.608 | 49.897 | 51.449 |
| Rust | 72.459 | 73.421 | 0.414 | 0.615 |

The comparison reproduces the same command and event counts, including
18 approvals in each Agent run. In the separate driver probe, the first
empty transaction after ready took 42.739 ms for Python and 32.505 ms for
Rust. Both trees had two driver processes. Rust had zero Python processes.
Time to confirm that all driver descendants exited was 118.587 ms and
20.084 ms respectively. No measured process was left behind.

**The release gate remains open.** Warm medians, p95s and sampled private
memory improved on all three paths. The first Agent launch regressed.
The cold CLI sample includes loading a separate executable. In normal use,
the native backend runs on a worker in an already running desktop app.
Measuring actual first-action latency in that app and verifying foreground
safety on a controlled desktop are still required.

## Reproduction

Use the same Windows checkout, a staged runtime and an optimized executable.
Run each row separately inside the Windows Job Object used by
[`scripts/test_windows.py`](../../scripts/test_windows.py). This run limited
aggregate CPU to 10%, aggregate committed memory to 1,920 MiB and child
processes to 32. Cargo had one build job. Allow at least 30 seconds between
benchmark launches and run no other test or build in parallel.

| Harness under `bridge/.venv/Scripts/python.exe -I -B` | Baseline | Candidate |
| --- | --- | --- |
| `qa/bench_native_agent.py` | `--python` | `--rust src-tauri/target/release/vayun.exe` |
| `qa/bench_native_agent.py --cold-drive` | `--python` | `--rust src-tauri/target/release/vayun.exe` |
| `qa/bench_driver_pipe.py` | `--python` | `--rust src-tauri/target/release/vayun.exe` |
| `qa/bench_native_agent.py --repeat` | `--python` | `--rust src-tauri/target/release/vayun.exe` |

## Verification on Windows

- `scripts/build-windows-app.ps1 -WithRuntime` produced the installed and
  candidate builds. Both passed the Windows binary path check and
  `scripts/check_runtime.py`. The first build was bundled with
  `npm run tauri -- bundle --bundles nsis`, using the runtime, license,
  Windows capture helper and local zlib settings. Only that installer
  was deployed with `/S /UPDATE`. The largest recorded job peak across
  these runs was 1,548.8 MiB.
- `cargo test --locked --lib --test mcp_mode --test update --test doctor --test voice_setup --no-fail-fast -- --test-threads=1`
  in `src-tauri` passed 545 library, 1 MCP discovery, 22 update, 27 doctor
  and 15 voice setup tests. Three ignored tests require manual hub timing,
  default audio devices or a live Qwen recording. The local planner test
  used a loopback fixture and denied the requested read. It never contacted
  a real model or opened the desktop driver. `cargo clippy --locked -- -D warnings`
  passed. The last addition after the candidate build was test-only.
- `npm run typecheck` passed. `npm run test -- --maxWorkers=1` passed 1,341
  tests in 31 files. `python -B -m unittest discover -s scripts/tests` reported
  OK with 224 tests and 39 skipped.
- `python -B -m pytest -q -m 'not live' bridge/tests` reported
  5,857 passed, 204 skipped, 3 deselected, 3 expected failures and one
  failure in `test_client_errors_and_timeouts_fall_back_to_the_app[error]`.
  The fixture received the local fallback decision. The in-memory SDK client
  then reported a closed connection while awaiting the step result.
  The same file passed all 17 cases in isolation and the unchanged
  `bridge/tests -k mcp` selection passed all 220 tests. Python bridge and
  reference fixture files were unchanged from `96c6b044`. The cause was not
  established. The full suite was not repeated.
- The suite commands above cover the Windows equivalents of
  `scripts/test.sh`. Skipped rapid launch tests and MCP stress tests
  to avoid repeated executable scans. No live provider, API key, audio,
  desktop capture, real clicks, typing, cross-platform build, portable
  demo or hosted CI run was used to validate this preview. There was
  no change to antivirus settings or to the default desktop backend.
