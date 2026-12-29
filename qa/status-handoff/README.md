# Windows status check and Handoff benchmarks

## OpenAI Decisions

Both runs used an isolated desktop and one native MCP client with the same
OpenAI Decisions provider, saved decision credential and `gpt-6-luna`.
The fixed test window (`qa/decision-target`, only in the history now) changed from Ready to
Saved on a timer. The only plan step was `wait`. The MCP client checked
foreground ownership, private prompts, the OCR labels and a visual marker.
Only the new short status label was eligible for the model. The PNG stayed
local. The two launches were over nine minutes apart. Each client started
at least 31 seconds after its GUI launch. No test generated a click or key.

| Measurement | [Before](status-before.json) | [After](status-after.json) |
| --- | ---: | ---: |
| Status request limit | 1.5 s | 5 s |
| Result | decision_unavailable | ready |
| Verified steps | 0 | 1 |
| Clicks or focus losses | 0 | 0 |
| Desktop ready | 2,888.801 ms | 29,507.713 ms |
| MCP startup to idle check | 712.627 ms | 1,617.472 ms |
| Complete plan | did not complete | 4,864.433 ms |

The new release's first desktop start was much slower in this sample.
The measurements include Windows startup and the isolated WebView profile.
They are not pure API times. The post-change plan includes an intentional
2.6-second wait, permission checks, OCR, the HTTPS request and a fresh
verification read. Do not infer the cause of the earlier generic error
from one pair. There was no automatic retry. The previous clickable test
also had an inconclusive hint. These runs changed both the classification
instructions and the cold-request budget, not the postcondition.
Only Decisions receives the longer timeout. Other status providers retain
the 1.5-second cap. The overall plan deadline and requirement to observe
the fresh result are unchanged.

Two regression tests for the request and MCP budgets failed before and
passed after the change. Run `cargo test --locked --manifest-path src-tauri/Cargo.toml --lib decisions_status_budget -- --test-threads=1` for those checks.

## Installed Windows build

The status fix in `903b7aaa` was packaged with the compact Windows
profile and zlib NSIS. The in-place update returned 0. Inspection verified
both packaged binaries and all 108 bridge source modules. The seven retired
modules were absent after installation. The existing settings file, mascot
and Codex configuration remained unchanged. The desktop app was reopened.
A fresh process using `vayun.exe --mcp --tools drive` listed all seven
tools and returned idle from `task_status` in 74.31 ms from launch.
An already disconnected client in the original conversation still reported
a closed transport. The check did not restart the host or restore old pipes.

| File | SHA-256 |
| --- | --- |
| Windows installer | `cb94fbfd064621e79f2b9b8b4fe05ad3b1ecd48e2773b082bf99aaaf0a554471` |
| Installed desktop | `a05e57a1f9f75d2d4f5fdc2ccb7c7df4ab7ba0d89cc151e3786c34810062cf8b` |
| Installed and benchmark MCP launcher | `b45b9bbb5e546c19c76a38e2d6836342003c99002861a3b4b17d6d7b1efdb0a2` |

The installation precedes the independent Handoff work below. The installed
desktop differs from the staged baseline executable by the three NSIS
marker bytes. The new Handoff build was measured separately.
Staged desktop SHA-256 before the change was
`576cb2a5645f79d826d8b94b918c997df4aece54dd85d46c9de35a4bd32635de`.
After the change it was
`61abc97c111380fed80a6cc01e037cf0102cf92cff1d16f0bba6bc52799739bf`.

## Windows Handoff

The [MCP probe](../bench_remote_demo.py) used a new isolated profile for
each build, one desktop and one copy of the same compact MCP launcher.
It ran nine different `run_task` requests on one authenticated connection
with the same scripted goal and `wait=true`. Each task completed in Dry
mode, displayed four steps and reported two completed reads. The probe
checked the last result again with `task_status`. There was no desktop
driver, external provider, automatic permission response or real input.

Cold means one new process, with OS caches and antivirus left alone.
Desktop time ends at publication of the endpoint. MCP time runs from
process launch to the first idle reply. The intentional gap of at least
31 seconds is excluded. The first task uses the connected client.
The warm distribution covers the next eight tasks, so its nearest-rank
p95 is the slowest observed sample. The process tree includes WebView
helpers. CPU figures are differences in cumulative time among sampled
processes. Private memory is the highest sample. The sum of process peak
commit can combine peaks from different times. The whole Windows job has
its own high-water mark in [jobs.csv](jobs.csv).

| MCP Handoff | [Before](demo-before.json) | [After](demo-after.json) |
| --- | ---: | ---: |
| Desktop process creation, ms | 1,142.54 | 28,134.80 |
| Desktop endpoint, ms | 21,331.57 | 47,704.81 |
| MCP process creation, ms | 24,350.08 | 20,179.35 |
| MCP to idle, ms | 24,930.74 | 20,195.14 |
| First run_task, ms | 7,111.78 | 4,129.00 |
| Warm task median, ms | 4,437.42 | 2,683.84 |
| Warm task p95, ms | 5,928.33 | 4,169.26 |
| MCP close, ms | 4.94 | 5.55 |
| First task CPU, ms | 578.13 | 437.50 |
| Eight warm tasks CPU, ms | 3,437.50 | 3,046.88 |
| Tree CPU to last sample, ms | 7,546.88 | 7,140.63 |
| Idle private memory, MiB | 252.37 | 234.87 |
| Peak sampled private memory, MiB | 296.29 | 288.38 |
| Sum of process peak commit, MiB | 343.43 | 317.00 |
| Highest sampled Python process count | 1 | 0 |
| Processes left behind | 0 | 0 |

Desktop readiness regressed by 26.37 seconds. The interval inside process
creation increased by 26.99 seconds. The time from process creation's
return to endpoint publication fell from 20.19 to 19.57 seconds.
The process-creation timer includes the Windows launch call and pipe setup.
There is no evidence here identifying a specific scanner as the cause.
MCP close was 0.61 ms slower. None of the probes changed antivirus settings.
Warm task time fell 39.5% and total sampled tree CPU fell 5.4%.
These figures describe one Windows pair on this machine.

The desktop comparison includes the original Python Demo's intentional
one-second delay per allowed read. The Rust script has no simulated delay.
OS process launch and WebView initialization were left in the startup
numbers, so one before/after pair cannot establish a stable cold-start
improvement or identify the source of the startup variance.

### Equal-delay worker check

The [bridge probe](../bench_native_agent.py) supplies `--fake --step-delay 0`
to both workers. It checks the same ordered messages for nine Agent tasks,
18 scripted permission replies, 31 fake Drive reads and clean termination.
This measures a standalone worker over pipes. The desktop normally runs
the Rust worker in-process. CPU is sampled in Windows accounting ticks.
A reported zero means the interval was below the measurable resolution.

| Scripted bridge | [Python](python.json) | [Rust](rust.json) |
| --- | ---: | ---: |
| Process creation, ms | 13.119 | 55.407 |
| First response, ms | 309.163 | 70.461 |
| First task, ms | 340.072 | 72.239 |
| Warm task median, ms | 49.379 | 0.345 |
| Warm task p95, ms | 53.530 | 0.638 |
| Cold task CPU, ms | 281.250 | 15.625 |
| Eight warm tasks CPU, ms | 15.625 | 0.000 |
| Warm private memory, MiB | 24.71 | 2.16 |
| Warm peak commit sum, MiB | 24.71 | 2.16 |
| Warm Drive read median, ms | 16.044 | 0.168 |
| Close, ms | 36.144 | 4.597 |

Creating the standalone Rust process took 42.29 ms longer. The first
completed task was still faster, and the process tree used less private
memory after eight warm tasks. These workloads do not measure a real
planner's network latency, model accuracy or driver performance. No
cloud Handoff support or removal of the full Python package is implied.

### Reproducing the offline measurements

Use a capped Windows job and a reviewed build of each revision, with the
same staged launcher. Use distinct unused report paths. Space independent
starts by at least 31 seconds. Run the first two commands on the baseline
and the last two after the change. The desktop probe does not use any
installed profile, and `--expect-native` only adds a check. It does not
select a backend.

```powershell
python -I -B qa/bench_remote_demo.py --exe src-tauri/target/release/vayun.exe --mcp build/launcher/vayun-mcp.exe --out build/demo-before.json
python -I -B qa/bench_native_agent.py --python
python -I -B qa/bench_remote_demo.py --exe src-tauri/target/release/vayun.exe --mcp build/launcher/vayun-mcp.exe --expect-native --out build/demo-after.json
python -I -B qa/bench_native_agent.py --rust src-tauri/target/release/vayun.exe
```

## Checks and limits

All builds, probes and tests in this pass ran sequentially under a Windows
Job Object using the repository guard with a hard 10% CPU limit, 1,920 MiB
aggregate committed memory limit and at most 32 processes. Cargo used one
build job and the Rust tests one thread. The [resource log](jobs.csv) includes
failed experiments. The first status probe failed, the paired budget tests
initially failed, and a missing trait import stopped the first Handoff compile.
After that fix, three tests reproduced the original pause, approval and
step-count issues. A second group reproduced mismatched starts, settings
changes and steering during an approval. All six passed in the final suite.

- `cargo test --locked --manifest-path src-tauri/Cargo.toml --lib --test mcp_mode --test update --test doctor --test voice_setup --no-fail-fast -- --test-threads=1`
  passed 610 library, 1 stdio, 22 update, 27 doctor and 15 voice setup tests.
  `cargo clippy --locked --manifest-path src-tauri/Cargo.toml -- -D warnings`
  passed. Model tests used a local stub and synthetic messages. They did
  not invoke a real local model or grant access to a real window.
- `scripts/build-windows-mcp.ps1 -Stage` built the status launcher.
  `scripts/build-windows-app.ps1 -WithRuntime -NativeDrive` built the
  desktop binaries. `scripts/check_runtime.py` checked staged imports.
- The [previous pass](../compact-drive/README.md) ran the unchanged UI,
  build-script and Python suites. TypeScript passed, 1,341 Vitest tests
  passed, 224 script tests ran with 39 skipped, and the offline bridge
  tests had 5,858 passes, 204 skips, 3 deselections, 3 expected failures and
  2,791 warnings. Those counts are separate from this Rust run.
- With `VAYUN_TEST_BRIDGE` set to the staged bridge, the selected
  `cargo test --lib --test input_settings -- --ignored --test-threads=1`
  filters `recognizes_synthetic_window_label`,
  `windows_ocr_through_visual_plan_to_an_approved_candidate` and
  `saved_switches_reach_a_single_running_drive_task` passed. The two OCR
  cases used synthetic pixels. The live-settings case used a fake desktop.
- `cargo test --test mcp_windows` passed 2 and
  `cargo test --test closed_diagnostics` passed 1. Both used the default
  features and spaced Windows launches. `cargo test --doc` found 0 tests.
  The Rust total is 681, counting each passing case once.
- `python -B qa/demo/selftest_cassette.py` initially failed on this
  Windows host because the model selection test required the Linux GIO
  directory. After isolating that menu setup in the Windows test, all
  9 passed. The test still checks recorded models and upstream selection.
  The five Linux Xvfb demo replays were not run on Windows.
- `python -B -m pytest -q -m "not live" bridge/tests/test_arbiter.py bridge/tests/test_area_stream.py bridge/tests/test_authorizer_input_settings.py bridge/tests/test_fake_agent.py bridge/tests/test_gate.py bridge/tests/test_hands_off.py bridge/tests/test_redact.py bridge/tests/test_scope.py bridge/tests/test_session.py`
  passed 580 tests with 8 warnings. The full unchanged UI, scripts and
  Python suites above were not repeated to limit process churn.
- The highest recorded job peak was 1,551.2 MiB. No runs changed antivirus
  policies. No optional manual hub timings, voice device tests, voice
  package comparisons, separate portable Python distribution, extra
  launcher feature matrix, non-Windows packaging or live model actions
  beyond the two authorized status checks were run in this pass.
  Those require separate profiles, platforms, hardware or explicit live
  authorization. Workflow lint runs in CI.
