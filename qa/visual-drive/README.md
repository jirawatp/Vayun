# Windows foreground Drive with visual plans · 26 December 2026

These are offline checks of two Windows builds. The reference is the
previous [foreground executable](../foreground/README.md). Both use the
compact release profile and bundled driver. The installed app was left
running on its previous version. No production profile or credential was
needed for these benchmarks.

## What was measured

- One release MCP process per build and 128 tasks on one authenticated
  loopback connection. Each task executes all three scripted four-step plans.
  The client checks the final reports, chosen indices, step counts, stop
  acknowledgement, EOF and exit. The app and provider replies are fixtures.
  The calls measure Rust MCP and plan processing, excluding desktop capture,
  actual model latency and approval time. The first sample includes process
  creation, MCP initialization and discovery, before the initial status call.
- One separate scripted agent session per build uses 31 reads, then closes.
  One separate driver session uses a single handshake and 31 empty operations
  over the actual Windows driver pipe. No window target, capture or input is
  supplied. The first read is separate from the remaining 30.
- A new Rust test runs local Windows OCR on a fixed 182 × 68 PNG. It passes
  the real numbered text and caption to the visual plan checker, simulates
  the provider's choice and checks recapture and final verification. There is
  no comparable OCR-only path in the earlier worker. A 1-pixel fixture tests
  stale PNGs, incorrect windows, invalid choices and changed labels.
- Each benchmark opens its own executable once. At least 30 seconds separate
  benchmark processes. Every test and build is in a Windows job with a 10%
  hard CPU cap, 1,920 MiB aggregate commit limit and one Cargo build job.
  See [job measurements](jobs.csv). Working set, private bytes and process
  CPU come from the target process trees. They exclude the test runner.
  Single launches include OS caching and security scanning. There was no
  attempt to flush caches or change antivirus settings.

## Results

Times are milliseconds. Launch, first use and close are single measurements.
Repetitive commands show medians. Sizes are binary units. The executable
increased from 13,313,024 to 13,378,560 bytes (+64 KiB).

| Metric | Before | After | Change |
| --- | ---: | ---: | ---: |
| Launch to initialized MCP client | 606.021 | 2675.522 | +341.5% |
| First status | 1.438 | 1.05 | -27.0% |
| Begin | 0.301 | 0.261 | -13.4% |
| Built-in decision plan | 3.344 | 2.758 | -17.5% |
| External status fixture | 5.251 | 4.451 | -15.2% |
| Vision fixture | 7.63 | 6.514 | -14.6% |
| Stop | 0.262 | 0.227 | -13.6% |
| Connection close to EOF | 3.651 | 3.361 | -8.0% |
| Scripted Drive first read | 78.932 | 61.446 | -22.2% |
| Scripted Drive warm read | 0.155 | 0.166 | +6.9% |
| Driver pipe ready | 734.642 | 640.193 | -12.9% |
| Driver pipe first empty read | 36.61 | 32.535 | -11.1% |
| Driver pipe warm empty read | 0.689 | 0.657 | -4.7% |
| MCP total CPU, ms | 1468.75 | 1296.875 | -11.7% |
| MCP private at 128, KiB | 3808 | 3940 | +3.5% |
| MCP peak working set, KiB | 13788 | 13840 | +0.4% |
| Scripted Drive peak commit, KiB | 2216 | 2224 | +0.4% |
| Driver tree peak commit sum, KiB | 58344 | 58908 | +1.0% |
| Driver tree CPU, ms | 515.625 | 437.5 | -15.2% |

The first launch of the new executable was slower. A separately paced
[relaunch of the same binary](session-relaunch.json) took 62.139 ms.
Its three warm plan medians were 3.162, 5.118 and 7.435 ms. The old
executable had run previously. These samples do not isolate cache,
scheduler or scanner effects. Do not attribute the difference to antivirus
or count the relaunch as the initial measurement.

For the main comparison, p95 for built-in, external and visual plans went
from 4.315, 6.533 and 9.390 ms to 3.391, 5.262 and 7.403 ms respectively.
The warm scripted Drive read added about 11 microseconds. **The no-regression
goal is still open.** The candidate's private memory increased by 132 KiB
against the reference. The second launch had a different baseline of
4,092 KiB. In both candidate trials private memory, handle count (147)
and thread count (7) were flat at each snapshot from task 8 through 128.
No child survived teardown. This is limited evidence against growth in
the scripted client. It does not establish leak freedom for the desktop app.

Windows OCR and indexing took 20.947 ms on the first synthetic frame and
a median 3.399 ms across the next eight in a debug test process. The test
then reached the approved candidate and verified a simulated result. These
figures exclude physical input, full-size captures, network calls, human
approval and the WebView. No prior native OCR path exists to compare.

| Raw records | Reference | Candidate |
| --- | --- | --- |
| One MCP process | [before](session-single-before.json) | [after](session-single-after.json) |
| Scripted Drive | [before](batch-before-drive.json) | [after](batch-after-drive.json) |
| Driver pipe | [before](batch-before-pipe.json) | [after](batch-after-pipe.json) |

The process snapshots count the driver and its helpers, including two
driver processes and two consoles in each pipe trial. The adapter made
one connection, sent one hello and ran 31 begin/finish pairs. Every
snapshot of the measured target trees reports zero Python processes.
The offline harness itself and the remaining Python test suite use Python.

## Reproduce

At the commit measured here, run the following one at a time from the project root, inside the Windows
test runner's job. Use one Cargo build job, one test thread and at least
30 seconds between executable launches. Move each raw result out of
`build/` before reusing the same output name. The first two measurements
used `before` and `after`. The repeat uses the existing `combined` label.

```powershell
& scripts/build-windows-app.ps1 -WithRuntime -NativeDrive
$py = (Resolve-Path bridge/.venv/Scripts/python.exe).Path
$exe = 'src-tauri/target/release/vayun.exe'
& $py -B -I qa/profile_mcp_session.py $exe after --single-client
Start-Sleep -Seconds 31
& $py -B -I qa/bench_native_agent.py --rust $exe --cold-drive
Start-Sleep -Seconds 31
& $py -B -I qa/bench_driver_pipe.py --rust $exe
Start-Sleep -Seconds 31
& $py -B -I qa/profile_mcp_session.py $exe combined --single-client
```

The synthetic OCR test needs the installed English Windows OCR language.
Only select this named optional test for OCR timing.

```powershell
cargo test --locked --manifest-path src-tauri/Cargo.toml --lib windows_ocr_through_visual_plan_to_an_approved_candidate -- --ignored --nocapture --test-threads=1
```

## Verification notes

- The initial full Windows bindings check exhausted the job budget.
  The job reported 1,923 MiB peak, below 2 GiB. A separate narrow set of
  Windows bindings for OCR compiled in 548 MiB. No ceiling was raised.
  The release build completed with a 1,578.8 MiB job peak. The binary path
  scan and staged `scripts/check_runtime.py` passed.
- Early red tests caught rejected full named observations, Decision routing
  and over-restrictive UTF-8 byte counting for Thai. The original Gray8 PNG
  conversion failed on this machine. The BGRA8 path passed. An early test
  fixture requested a screen-only check for a visual branch, which the
  planner correctly refused. The corrected fixture uses exact text.
- `npm.cmd run typecheck` and `npm.cmd run test -- --maxWorkers=1` passed,
  with 1,341 tests in 31 files. `python -B -m unittest discover -s scripts/tests`
  ran 224 tests, 39 skipped. Expected CI error-path fixtures printed warnings.
- `cargo test --locked --manifest-path src-tauri/Cargo.toml --lib -- --test-threads=1`
  reported 585 passed and 6 ignored. Clippy with `-D warnings` passed.
  Both optional synthetic OCR checks also passed. The doctor, update,
  voice setup, MCP discovery and scripted live-settings integration suites
  passed 27, 22, 15, 1 and 1 tests respectively.
- An overbroad optional-test selection also started two Windows voice replay
  cases. Both failed. One required a recording which was absent. The other
  received a disconnected Demo response without a ready event or a configured
  voice provider. Neither was retried. The offline run excludes those cases.
- The debug checkout regression reproduced a missing driver under a local
  `.venv`. The follow-up selects that driver only in debug builds when a
  packaged runtime is absent. The final library suite reported 586 passed
  and 6 ignored. Both `mcp_windows` tests passed, including shutdown with
  stdin open. The scripted portable demo test was ignored because there
  was no dedicated demo export. Clippy and targeted formatting checks
  passed. No Rust doc tests were defined.
- `python -B -m pytest -q -m 'not live' bridge/tests` finished with 5,858
  passed, 204 skipped, 3 deselected, 3 expected failures and 2,793 warnings.
  Skips include platform-specific and optional dependencies. The Windows
  suites stand in for the Unix shell runner. There was no Linux/Xvfb replay,
  macOS build, hosted CI, installer build or live desktop interaction in
  this comparison. The test did not exercise a real model or account.
  The high-frequency stress suites were intentionally excluded.
- The measured release corresponds to `131e4e19`. The later development
  lookup is compiled only under debug assertions. The installed copy of
  Vayun and its MCP processes were left alone.
- The `closed_diagnostics` integration test passed with the two Windows
  process launches separated by 30 seconds. The launcher can close its
  diagnostics pipe without crashing the command.
