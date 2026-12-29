# Windows foreground Drive acceptance · 26 December 2026

The release executable used for the passing run was
`ca31b1437f7b06a276d3d8e274ec46765876ef5448cd5f5c12152d9be96fee23`.
The [raw live measurements](foreground.json) are for an authorized test
on the visible desktop. The task used MCP, a private form for every step,
and one Rust worker in the desktop process. The external QA client used
Python. The Windows driver and its capture helper were the real bundled
programs. We made no provider calls.

| Operation | Time in ms | Independent result |
| --- | ---: | --- |
| Launch isolated desktop to MCP metadata | 1664.738 | Separate temporary profile |
| Begin | 146.472 | Accepted after discovery and idle check |
| First read | 2553.762 | 382 × 192 PNG with both color markers |
| Move | 708.000 | Entered green once, cursor on requested pixel |
| Read after move | 689.616 | Both colors verified |
| Click | 840.145 | One button-down/up pair on red |
| Read after click | 760.161 | Both colors verified |
| Type | 884.003 | Seven exact characters matching `Vayun42`, no Enter |
| Last read | 717.517 | Both colors verified, zero focus losses |
| Finish | 1.117 | Done |

The seven operation timings include a deliberate 600 ms stability check
inside each private approval. The test also waits between calls. The median
of the three later reads was 717.517 ms. These are end-to-end client
measurements under the cap.

Earlier attempts stopped at input encoding, focus transfer, obscured
windows or pointer movement. One attempt recorded a mouse entry before
the plan started and lost focus. No input was dispatched by the agent in
any of those attempts. The external focus helper needed to release its
own overlays first. The driver's additional 53 × 55 pointer window also
obscured the target after a successful read. A regression test failed
before the driver launch supplied `COMPUTER_USE_POINTER=0` and passed
afterwards. This only disables that duplicate visual. Physical input,
Vayun's visible task UI, approval, identity and occlusion checks remain.

The run used the operator's explicit one-plan answer supplied to the
test client. The checked-in reproduction asks for a fresh interactive
confirmation with a random challenge. No answer is stored in the repo.

## Cold start and warm operations

`before` is the already-seen original release candidate from the previous
[Agent report](../native-agent/README.md). `after` is the first compact
build. `opt` adds explicit selection. `fixed` is the accepted binary on
its first launch. `repeat` uses that same file once its first launch has
completed. Raw JSON filenames match the row labels with a dash.

The first launch of the original candidate in the [previous session](../native-agent/rust.json)
was 2969.821 ms. The first launch of the final file was 2777.212 ms
(6.5% less in these two samples). Of that, 2762.733 ms elapsed before
the client had a process. File size fell from 17,450,496 to 13,313,024 bytes.
A process creation interval includes Windows and client work. This cannot
identify a particular scanner. There is only one first launch per binary.
Warm runs and the fresh-process repeats are separate comparisons. The
results do not establish a general speedup or resource parity.

Times in milliseconds. Commit and working set are sampled process-tree
peaks in MiB. CPU sums the measured phase deltas. For the Agent row the
warm operation is a complete scripted task. Drive times a read and pipe
times a begin/finish pair.

| Build and path | Cold | Process creation | Warm median | Warm p95 | Commit | Working set | CPU |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| before agent | 77.724 | — | 0.3782 | 0.7302 | 2.176 | 10.219 | 15.625 |
| before drive | 79.050 | — | 0.1315 | 0.2111 | 2.195 | 10.273 | 15.625 |
| before pipe | 392.295 | — | 0.6588 | 0.9167 | 58.543 | 95.785 | 609.375 |
| after agent | 2704.293 | 2682.463 | 0.6556 | 1.0647 | 2.168 | 10.551 | 0.000 |
| after drive | 77.875 | 62.525 | 0.1681 | 0.2132 | 2.156 | 10.750 | 15.625 |
| after pipe | 1344.049 | — | 0.7730 | 1.0755 | 58.090 | 96.035 | 609.375 |
| opt agent | 2681.175 | 2662.576 | 0.8337 | 2.5081 | 2.172 | 10.684 | 15.625 |
| fixed agent | 2777.212 | 2762.733 | 0.4898 | 0.6941 | 2.168 | 10.914 | 15.625 |
| repeat agent | 100.592 | 70.024 | 0.8357 | 1.5873 | 2.160 | 10.660 | 31.250 |
| repeat drive | 70.751 | 53.876 | 0.1836 | 0.4589 | 2.168 | 10.738 | 31.250 |
| repeat pipe | 427.543 | — | 0.7751 | 1.0329 | 57.406 | 93.969 | 531.250 |

## Method and scope

Windows 11 x64. Tests, builds and packaging run serially with the Windows
Job Object in [test_windows.py](../../scripts/test_windows.py). The CPU
hard cap is 10% of the machine. The job commit ceiling is 1,920 MiB for
the entire process tree. See [jobs.csv](jobs.csv) for whole-job peaks
including test infrastructure and interrupted attempts. Antivirus and other
system processes outside the job are not measured by this limit. No scanner
settings, signing settings or caches were changed. Repeated Vayun launches
were spaced by at least 31 seconds.

The synthetic probes use [bench_native_agent.py](../bench_native_agent.py)
and `qa/bench_driver_pipe.py`, which is only in the history now, with
`--rust src-tauri/target/release/vayun.exe`. Run Agent first on the newly
built binary, then the independent `--cold-drive` variant, then the pipe
probe. Each measurement uses one process and a persistent connection.
The synthetic Agent finishes four scripted steps, with eight warm tasks.
Drive performs a first simulated read and 30 warm reads. The driver pipe
negotiates protocol 6 with input disabled, then runs one empty transaction
and 30 warm transactions. No image acquisition or model latency is part
of these timings. A zero CPU sample may be below the Windows accounting
resolution. The optional entry clock is only recorded when the two clocks
agree on ordering. Process creation time is measured independently.

### Manual acceptance

Use a reviewed release with the feature and staged driver. Build
[the standalone Rust target](../foreground-target/main.rs) with
`cargo build --locked --manifest-path qa/foreground-target/Cargo.toml --target-dir build/fixture-target`.
Run [check_windows_foreground.py](../check_windows_foreground.py) with
the bridge's Python on an interactive Windows desktop only after the
operator has requested the test. Confirm the exact plan at the console.
Focus the new test window and leave the pointer and keyboard alone.
Esc closes the fixture. Stop if focus changes. Never automatically repeat
a partially delivered input.

This local client starts an isolated desktop and the real release
`--mcp --tools drive` server with an ephemeral profile, no provider keys
and a PID restriction. Discovery and task status precede `begin`.
The test checks one private elicitation per operation and verifies the
target's HWND, PID, random title, focus and geometry. It validates the
PNG and nine pixels on each color marker at each read. The fixture
counts mouse entry, one matching down/up pair and exact character
delivery after that click. No Enter or clipboard operation is requested.
There is no screenshot, window name or user response in the report.
The direct test client is separate from Codex's installed MCP connection.

## Installation and checks

The installed code is `e84b5199`. The [voice status change](../../src-tauri/src/voice_setup/packaged.rs)
was developed and tested afterwards and is not in that installer.

| Local artifact | SHA-256 |
| --- | --- |
| Previous setup saved in `build/Vayun_0.3.0_x64-before-native-drive-setup.exe` | `914d2ce6265a18e9fe2489df5c0ee22b15ccdbef933ff733d27c46d1005a1790` |
| NSIS setup | `287673384f07d061fae1ecf75dbdb8a638c5490572699e1d1a1356e729daf215` |
| Installed executable | `9ae162c7af322d21d1f2a226721d24ee4cb8a3fe6f90377046524b28be7e5241` |

- `scripts/build-windows-app.ps1 -WithRuntime -NativeDrive` passed the path
  scan. `scripts/check_runtime.py` passed against the release staging area
  and installed runtime. `npm run tauri -- bundle --bundles nsis` used the
  runtime, licenses, screen-stream helper and zlib configurations.
  Verification of the extracted executable found only the three NSIS marker
  bytes changed. All 108 Python modules matched. The authenticated old app
  reported idle before `/S /UPDATE` exited with code 0. Settings, Lumi and
  Codex config hashes were unchanged. No retired module reappeared.
- The reopened installed app answered `task_status` with `idle` through
  a new client using the configured executable, arguments and tool list.
  A fresh Codex app-server discovered all seven Drive tools including
  `run_plan` with visual choices. The conversation's original stdio
  transport still reported `Transport closed` after the installer stopped
  its server. The host application was left running.
- `cargo test --locked --manifest-path src-tauri/Cargo.toml --features native-drive --lib --test mcp_mode --test update --test doctor --test voice_setup --no-fail-fast -- --test-threads=1`
  passed 551 library, 1 MCP, 22 update, 27 doctor and 15 voice tests on
  the installed revision. Three ignored tests cover manual loopback timing,
  physical audio devices and a live Qwen relay. The earlier input regression
  checks failed before implementation. A routing test initially used a Demo
  fixture and was corrected to select a configured model. One intermediate
  build failed on a formatting edit. Its source was corrected before release.
- After the Windows voice status migration, the same command restricted to
  `--lib --test voice_setup` passed 554 and 15 respectively. The ignored
  comparison ran separately via `--lib voice_setup::packaged -- --include-ignored --test-threads=1 --nocapture`.
  All four cases passed. One packaged Python probe and a Rust metadata
  check returned 135,013,862 missing bytes in an empty temporary profile.
  The probe took 149.231 ms and the Rust first call took 0.475 ms. For
  30 subsequent Rust calls the median was 0.1721 ms and p95 0.3109 ms.
  No second Python launch was used for this comparison.
- `cargo clippy --locked --manifest-path src-tauri/Cargo.toml --features native-drive -- -D warnings`
  passed on both revisions.
- `npm run typecheck` succeeded. `npm run test -- --maxWorkers=1` passed
  1,341 tests in 31 files. `python -B -m unittest discover -s scripts/tests`
  reported OK with 224 tests and 39 skipped.
- `python -B -m pytest -q -m 'not live' bridge/tests` completed with 5,858
  passed, 204 skipped, 3 deselected, 3 expected failures and 2,792 warnings.
  The previous reference-client connection failure did not recur in this run.
  The earlier failure's root cause remains unconfirmed.
- These are the Windows equivalents of the suites in `scripts/test.sh`.
  Platform and dependency skips include non-Windows packaging and optional
  driver-patch fixtures. The only authorized live input was the isolated
  test described here. There was no live provider or microphone request,
  audio replay, hosted CI, cross-platform package, portable demo or
  rapid-launch stress run. Those require different platforms, credentials,
  devices or higher launch rates. The highest whole-job peak recorded was
  1,538.7 MiB. The passing desktop acceptance job peaked at 487.5 MiB.
