# Windows startup, MCP shutdown and Cloud Handoff

## Method

The paired [preflight](../bench_cloud_handoff.py) uses one fresh desktop,
a new WebView profile, a blank OpenAI credential, five requests and one
unchanged MCP launcher. It requires five matching missing-key failures,
an idle initial state and no driver activity or leftover processes. The
Windows Job Object caps the entire test or build at 10% CPU and 1,920 MiB
committed memory, below the requested 2 GiB limit. Jobs run serially.
Each probe waits at least 31 seconds between starting the desktop and
the launcher. Timings exclude that deliberate gap.

The reference is the [earlier Windows preflight](../cold-cloud/cloud-before.json).
The two limits are 11,229.89 ms from requesting a fresh process of a
previously run executable to endpoint publication and 7.7058 ms from
closing MCP stdin through process completion and checking stderr.
The app still creates the bar, edge strips, tray and shortcuts before
publishing its endpoint. Endpoint publication does not measure the first
painted frame. A newly linked file has a separate first-execution result.

The [shutdown observer](../cloud_close.py) holds a query-only handle
to the launcher and verifies its creation time before interpreting
GetProcessTimes. It separates exit from the caller's wait and stderr
read. A clock discrepancy above 2 ms or an out-of-interval exit yields
unavailable split times. This never substitutes for the total interval.
For example the [first execution](ring-new.json) took 581.66 ms to close,
including 1.70 ms to Windows process exit and about 579.93 ms until the
client resumed. This locates the delay in that run. It cannot identify
what scheduled the client or establish the cause of the earlier spike.

## Earlier trials

The first revised build reordered native startup and removed unused
overlay event delivery. During its [first repeat](repeat.json) a separate
WSL workload was using about 62% of CPU. This run took 15.82 seconds.
A [later repeat](repeat2.json) took 11.46 seconds. Both exceeded the
desktop limit. A diagnostic running the previous build on only one
logical processor was slower and the fourth request was declined.
That setting was discarded. A failing ordering test reproduced delivery
of a terminal result to a client before the UI queued its own cleanup.
The app now queues terminal events first and retains the original order
for approvals. The final startup change builds hidden edge strips at
one logical pixel, avoids unregistering an empty shortcut set and reuses
the settings already loaded for startup.


## Two timing requirements

The fixed comparison uses three successive fresh profiles on the revised
executable after its separately recorded first run. The two medians must
each be at or below the reference. System load was checked before the
series. The earlier [reference](../cold-cloud/cloud-before.json) and
[previous Rust result](../cold-cloud/cloud-repeat.json) were each single
samples. The [pre-change rerun](before.json) is the current session's
check on the previous Rust build.

| Measurement | Reference | Previous Rust | Rerun | [Run 1](ring1.json) | [Run 2](ring2.json) | [Run 3](ring3.json) |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Desktop process creation, ms | 51.29 | 53.15 | 54.41 | 52.76 | 52.10 | 54.79 |
| Desktop to MCP endpoint, ms | 11229.89 | 11828.38 | 12397.94 | 10038.17 | 10387.73 | 10396.48 |
| After process creation, ms | 11178.61 | 11775.24 | 12343.55 | 9985.41 | 10335.64 | 10341.70 |
| MCP to idle, ms | 360.33 | 359.53 | 352.54 | 328.31 | 165.70 | 155.45 |
| First key check, ms | 21975.17 | 2356.83 | 2933.39 | 2318.37 | 2375.03 | 2319.39 |
| Four warm checks, median ms | 1783.47 | 1471.79 | 1482.42 | 1481.36 | 1488.20 | 605.72 |
| Slowest warm check, ms | 3570.26 | 2378.89 | 2373.51 | 1782.47 | 1788.77 | 2375.01 |
| Sampled peak private memory, MiB | 218.10 | 183.82 | 182.62 | 185.05 | 189.44 | 186.73 |
| Tree CPU through last sample, ms | 4921.88 | 2890.63 | 3156.25 | 2718.75 | 2515.63 | 2562.50 |
| Total MCP close, ms | 7.71 | 583.02 | 4.24 | 4.99 | 577.32 | 3.99 |
| Windows exit time from EOF, ms | — | — | — | 2.07 | 1.39 | 1.52 |
| Time from exit to wait return, ms | — | — | — | 2.88 | 575.90 | 2.44 |

Desktop readiness took **10,387.73 ms** at the median. All three runs
met the 11,229.89 ms reference. MCP shutdown took **4.9882 ms** at
the median. Two of three runs met the 7.7058 ms reference. In run 2,
Windows recorded process exit after 1.39 ms and the caller returned
575.90 ms later. The foreground launcher did not change. Delays over
half a second still occur. The earlier 583 ms observation was intermittent
even on the old build. This comparison cannot establish a change in the
tail latency of the caller.

Warm timings measure only validation of a missing task key. They do
not predict network or model latency. Peaks are sampled private memory
across the application tree, separate from whole-job committed memory.
Retained [first build](first.json), [first run of the revised build](ring-new.json)
and all subsequent runs include the measured Windows process creation time.


## OpenAI text probe

The operator explicitly authorized up to two one-shot runs with the
existing OpenAI credential from Decision settings. A separate local
helper supplied the task credential to the disposable process in memory.
It was never saved as a main model key. The installed desktop retained
its Ollama configuration. The app itself has no cross-provider or
Decision Model credential fallback.

The [probe](../check_cloud_handoff_openai.py) uses an empty driver
directory, no worker runtime, a fresh WebView profile, MCP Handoff,
a fixed text-only goal and one exactly matched sharing question. Other
questions are declined. Success requires the same task ID, expected
answer and no actions in both `run_task` and `task_status`. The 31-second
launch gap is outside the task latency. Only fixed error categories,
timings and verification flags are retained for these attempts.

1. [Attempt 1](openai-1.json) reached consent. The task returned a
   generic provider error in 5,322.51 ms. This includes time to admission
   and consent. A separate credential-free TLS handshake succeeded without
   sending an HTTP request. It cannot explain the first failure.
2. The original three-second connection timeout now applies only to
   loopback connections. Hosted HTTPS allows 15 seconds within the same
   45-second turn and 240-second task budgets. Cancellation and the
   no-retry policy are unchanged. After [five offline checks](tls-new.json),
   [attempt 2](openai-2.json) returned the category for HTTP 403 or 404.
   The task took 8,887.87 ms with 5,916.89 ms after consent. The first
   two attempts used `gpt-5.4-mini`. Neither passed. That version could
   not distinguish the two statuses, and neither response body was logged.

## Reproduction and scope

Use the Windows Job Object in `scripts/test_windows.py` with 10% CPU,
1,920 MiB aggregate commit and one build or test job at a time. Run
`scripts/build-windows-app.ps1 -WithRuntime -NativeDrive` and check
the staged interpreter with `scripts/check_runtime.py`. Use the same
reviewed standalone launcher for comparisons. The offline command was

```powershell
& bridge/.venv/Scripts/python.exe -I -B qa/bench_cloud_handoff.py --exe src-tauri/target/release/vayun.exe --mcp build/launcher/vayun-mcp.exe --expect rust --out build/unused-report.json
```

Choose an unused output path for every trial. Keep an additional pause
between probes. Do not treat the wall time of the test process as the
startup benchmark. The OpenAI check is separate and requires explicit
authorization for each potential charge. It is never part of this command.
The probe takes `--live-openai`, an explicitly chosen `--model` and
the same file arguments as the offline check, without `--expect`.
Do not reuse the one-off credential arrangement from this session.

The [guarded job ledger](jobs.csv) includes intentionally failing tests
and intermediate diagnostics. A successful job indicates completion of
that command. The two timing limits use the samples above. No test
disabled antivirus, created an exclusion or cleared the file cache.

- `npm run typecheck` and `npm run test -- --maxWorkers=1` passed with
  1,347 UI tests.
- `cargo test --locked --manifest-path src-tauri/Cargo.toml --lib --test mcp_mode --test update --test doctor --test voice_setup --no-fail-fast -- --test-threads=1`
  passed 624 library tests and 65 integration tests. Six library tests
  were ignored by default. Both synthetic Windows OCR tests and the
  staged `input_settings` check passed separately. The remaining manual
  timing, packaged voice comparison, real audio and Qwen replay checks
  were outside this task. The library tests and `cargo clippy --locked
  --manifest-path src-tauri/Cargo.toml -- -D warnings` also passed
  after splitting the two HTTP failure categories.
- `python -B -m unittest discover -s scripts/tests` ran 229 tests,
  including 5 shutdown and profile checks. 39 were skipped.
- `python -B -m pytest -q -m 'not live' bridge/tests` completed with
  5,858 passed, 204 skipped, 3 deselected, 3 expected failures and
  2,792 warnings. These include dependency deprecations.
- The native Windows release build and staged runtime checks passed.
  The Windows equivalents of the suites in `scripts/test.sh` ran
  individually. No real desktop input, other cloud providers, other
  operating systems or long-duration soak checks were exercised.
  Packaging, default selection and installation are gated on a successful
  live Handoff. No live default or installed upgrade is claimed.

Peak committed memory for the largest guarded job was 1,552.5 MiB.
The regression tests for the exit probe, terminal-event delivery, remote
connection budget and failure categories were run before each fix and
confirmed after it. Both OpenAI checks failed. With the initial scope of
two attempts exhausted, subsequent error handling changes were verified
offline only. They cannot recover the missing HTTP status retroactively.

## Model discovery follow-up

One separately authorized [GET /v1/models](list-1.json) returned HTTP
403 in 593.6 ms. The operator confirmed that the available credential
cannot call Chat Completions. Discovery stopped after one request. No
additional completion, model fallback, application launch or installation
occurred. This response applies to discovery only. It does not identify
the status of either earlier completion. The one-off helper was removed.
