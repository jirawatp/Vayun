# Vayun desktop MCP after removing the Python server

The default Windows executable handled Drive, Handoff and Decision requests
without a Python MCP child. Each Rust workload had four processes at four
connections, compared with twelve in both Python workloads. Every measured
process tree was empty after shutdown. This sample checks the migration.
Performance approval remains open.

## Desktop results

Timings below are medians in milliseconds, with separate rows for maxima.
Counts are per build. Memory and CPU are single snapshots of four connected
clients, excluding the separate FakeApp.

| Metric | Count | Drive Python | Drive Rust | Handoff Python | Handoff Rust |
| --- | ---: | ---: | ---: | ---: | ---: |
| Cold start and discovery | 4 | 921.361 | 70.862 | 1110.321 | 100.152 |
| Slowest cold start | 4 | 2475.714 | 2998.525 | 1340.724 | 124.762 |
| First authenticated status | 4 | 4.252 | 1.104 | 5.141 | 2.025 |
| Slowest first status | 4 | 6.016 | 1.149 | 6.023 | 2.688 |
| Warm status | 30 | 2.262 | 0.080 | 2.287 | 0.179 |
| Begin Drive or start a Handoff task | 8 | 2.492 | 0.450 | 3.952 | 0.738 |
| Stop | 8 | 2.256 | 0.367 | 3.706 | 0.598 |
| Close | 4 | 90.778 | 4.158 | 188.862 | 7.975 |
| Idle private MiB | 1 | 198.73 | 7.53 | 197.99 | 7.57 |
| Active private MiB | 1 | 201.50 | 8.25 | 197.99 | 7.57 |
| Cumulative CPU ms at idle snapshot | 1 | 3078.125 | 78.125 | 3875.000 | 109.375 |
| Python children at idle | 1 | 4 | 0 | 4 | 0 |

The first Rust Drive process took 2998.525 ms. Its other three launches
took 66.887–73.836 ms. The sample cannot identify a cause. The executable
grew from 15,017,984 to 17,127,936 bytes. Those sizes exclude the bridge
and runtime. There are too few independent starts to certify p95 or claim
all previous limits pass. No sample was discarded.

The additional Rust Decision run checked 453 commands with eight plans per
case. Median plan times were 3.399 ms for built-in checks, 6.031 ms with
mock external replies and 8.354 ms for visual choices. The first authenticated
status ranged from 1.107 to 11.809 ms. There is no paired pre-change Decision
trial here. These numbers exclude actual inference and network latency.

## What was measured

Windows x64, 26 December 2026. Each trial used four separate stdio clients, an
isolated temporary home and an authenticated loopback FakeApp. All four clients
remained open during the warm calls. The harness checked tool discovery,
commands, responses and closure with a request in flight. It collected counters
for each server and its descendants. No real screen, input, saved settings,
user credentials or model service participated.

- [Before](python.json) used the previous staged desktop command and Python
  bridge. A local copy of the sample runner from revision `003293d1`
  called `scenario.trial(exe, False, pacer=pacer)` for Drive and Handoff
  so the old executable could start its own server. This was measured before
  replacing the staged files. The executable hashes and sizes are in the JSON.
- [After](rust.json) used the regular desktop release built by
  `scripts/build-windows-app.ps1 -WithRuntime`. The same command line,
  `vayun.exe --mcp --tools drive` or `--tools handoff`, pointed at a
  nonexistent bridge directory. [The runner](../profile_mcp_release.py)
  used `--through decision`. Each launch waited at least 30 seconds after the
  previous initialization, including at scenario boundaries.
- Cold start ends at initialization and discovery on a fresh process. The first
  status request includes authentication. Warm status uses the existing
  connection. The operating system cache was left intact. Measurements are
  sequential, one trial per build, with changing background load.
- Private memory is the sum of private bytes at the snapshot. Working sets
  can count shared pages multiple times. CPU time is cumulative across the
  process tree up to each snapshot. Neither counter represents idle CPU rate.
  [Job peaks](jobs.csv) include the test harness, compilers or build tools
  for that job. The Windows Job Object enforced a 10% CPU hard cap and
  1,920 MiB aggregate committed memory per job. Jobs ran one at a time.

Run `python -I -B qa/cutover/compare.py` to validate the saved samples and
print [the full comparison](summary.csv) without starting Vayun. It checks
spacing, counts, command totals, Python processes and teardown. The table
retains the slowest sample in each group. A snapshot with n=1 is a single
reading. The previous [performance limits](../../docs/performance.md) still
apply to release decisions.

## Checks on the Windows checkout

The test and build commands below ran through the Windows job guard in
[scripts/test_windows.py](../../scripts/test_windows.py), with one Cargo job,
one Rust test thread, one Vitest worker and live testing disabled. All Cargo
commands used `--locked --manifest-path src-tauri/Cargo.toml`. These are
the local suites from `scripts/test.sh` plus targeted checks.

| Check | Result |
| --- | --- |
| `scripts/build-windows-app.ps1 -WithRuntime` with the existing staged runtime and assets | Release built. The Windows path check passed. The executable has the native connection diagnostic and no Python MCP module name. |
| Staged interpreter with `-B -s scripts/check_runtime.py` and staged bridge on its import path | Agent, Cloud voice and Qwen packages loaded. The import check found none of the six retired modules. |
| `qa/profile_mcp_release.py src-tauri/target/release/vayun.exe --through decision` | 12 paced client launches, 0 leftover processes. All three workloads passed. |
| `cargo test --lib --test mcp_mode --test update --test doctor --no-fail-fast -- --test-threads=1` | 518 library, 1 MCP, 22 update and 27 doctor tests passed. Three ignored tests cover manual latency and real audio endpoints or a live relay. |
| `cargo clippy -- -D warnings` | Passed. |
| `cargo test --test input_settings -- --ignored --test-threads=1` against the staged fake driver | 1 passed. A settings change reached a running Drive task. |
| `npm run typecheck` and `npm run test -- --maxWorkers=1` | TypeScript passed. 1,341 tests passed in 31 files. |
| `python -B -m pytest -q -m "not live" bridge/tests` | 5,858 passed, 204 skipped, 3 deselected, 3 expected failures and 2,792 warnings. |
| `python -B -m unittest discover -s scripts/tests` | 223 ran, 39 skipped, no failures. |
| `python -B qa/linux-smoke/selftest_smoke.py` | Synthetic X server self-test reported 0 failures. |
| `uv build --python <bridge-python> --out-dir build/cut-dist bridge` | Wheel and sdist excluded the tests and six retired modules. Only the bridge CLI remains in the wheel. |
| `rustfmt --check` on changed MCP entries, build script, native module and CLI tests, PowerShell parser and Python syntax checks | Passed. 23 Python scripts parsed. |
| `cargo test --features mcp-launcher --lib --test mcp_windows --no-fail-fast -- --test-threads=1` | 518 library tests and all 3 Windows integration tests passed. The same 3 library tests were ignored. |
| `cargo clippy --features mcp-profiler -- -D warnings` | Passed for both binaries. |

The first baseline attempt failed on an old QA import before launching a
server. Updating the import to the test reference fixed it. The first offline
packaging attempt lacked Hatchling in the cache. The isolated build then
resolved its build dependencies and passed the archive inspection. Both failed
attempts remain in the job log.

The high-frequency `--stress` wire and repeated performance runs were skipped
to avoid overlapping antivirus scans. The two-process `closed_diagnostics`
integration test also starts consecutive processes. No real desktop, screen
capture helper, model, voice hardware, installer, portable demo, clean-VM
deployment, macOS or Linux application run was performed. This checkout
used the existing staged Windows runtime. The full platform and optional
dependency matrix remains for CI. The installed app, Codex configuration
and antivirus settings were left alone.
