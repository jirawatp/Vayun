# Windows MCP startup and memory

The [previous visual plan build](../visual-drive/README.md) is the reference.
Measurements use one client running 128 tasks against a local scripted app.
Each task runs a four-step plan for each of three decision modes. These are
client and protocol costs. They exclude the desktop, real OCR and model time.

## Process launch

`qa/profile_mcp_session.py <path> combined --single-client` reports elapsed
time from before process creation to completion of discovery, then the first
status request separately. A repeat is a new process using an already launched
binary. Only the first run of a freshly built binary is labeled first. No cache
flush or antivirus changes. Measurements are individual samples in ms. Creation
includes Windows process setup and asyncio pipe setup. The split at process
birth uses GetProcessTimes when compatible with the elapsed clock. It cannot
identify an antivirus product or attribute latency to a specific service.

| Executable and condition | Create | Initialize and discover | Total |
| --- | ---: | ---: | ---: |
| [Previous desktop, first after build](../visual-drive/README.md) | — | — | 2675.52 |
| [Previous desktop, already run](before.json) | — | — | 543.74 |
| [Previous desktop, repeated](baseline.json) | 56.79 | 17.18 | 73.97 |
| [New launcher, first after build](new-first.json) | 2176.97 | 12.99 | 2189.96 |
| [New launcher, repeated](new-repeat.json) | 438.37 | 11.69 | 450.06 |
| [New launcher, later repeat](new-settled.json) | 426.41 | 11.54 | 437.95 |
| [Current desktop, after live tests](new-app.json) | 183.49 | 62.58 | 246.07 |
| [Current desktop, repeated](new-app-repeat.json) | 61.51 | 17.35 | 78.86 |

[An older standalone build](before-small.json) is included for context. It is
a different revision and is excluded from the desktop comparison.

## Warm work and resource use

Times are medians in ms, CPU is cumulative process time in ms, sizes are KiB.
Private bytes are sampled after stopping task 128. Peak working set is the
Windows process high water mark. These numbers are distinct from the test
job's aggregate peak commit. All benchmark clients exited without children.

| Executable | Built-in | External | Vision | CPU | Private | Peak working set |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| [before](before.json) | 4.016 | 6.490 | 9.438 | 1812.50 | 4016 | 13808 |
| [baseline](baseline.json) | 2.913 | 4.458 | 6.565 | 1296.88 | 3948 | 13772 |
| [new-first](new-first.json) | 3.207 | 5.382 | 7.356 | 1265.63 | 2472 | 9880 |
| [new-repeat](new-repeat.json) | 3.184 | 5.251 | 7.710 | 1375.00 | 2748 | 9840 |
| [new-settled](new-settled.json) | 3.190 | 5.358 | 7.635 | 1406.25 | 2488 | 9860 |
| [new-app](new-app.json) | 15.353 | 24.285 | 33.535 | 4250.00 | 2916 | 12932 |
| [new-app-repeat](new-app-repeat.json) | 3.399 | 5.646 | 7.888 | 1468.75 | 2888 | 12936 |

The launcher's first run was about 18% shorter than the previous desktop's
first run. This is a comparison between builds at different times. Startup
is still sensitive to Windows process creation. The last launcher's repeat
took 438 ms including 426 ms to create the process. The current desktop repeat
took 79 ms and used 27% less private memory than the previous desktop repeat.
In that run the first 2.04 ms preceded process birth, another 59.48 ms elapsed
until the pipes were ready, and discovery took 17.35 ms.

The new desktop's 246 ms sample also had unusually high process CPU and warm
times. It is included above. These results show lower private and peak working
memory in both variants. They do not establish a universal speedup, parity of
CPU cost, or the cause of the launch variance. Keep existing desktop clients
on `vayun.exe --mcp`. The smaller launcher is an option for memory-constrained
clients that keep their process alive.

## Windows acceptance checks

The test builds the actual release application, its separate Rust stdio
server and a visible, disposable window with independent Win32 counters.
The server is bound to a separate Vayun profile and the target PID. The
client checks the title, foreground owner, geometry, OCR, actual green and
red pixel regions, expected private prompts, click target, mouse events and
a second blue marker for Saved. Only a human-authorized, fixed test scenario
may run. An API profile must be active before the MCP hub starts. Changing the
settings file alone after the hub opens does not authorize a new destination.

- [Local decision](local.json) verified one step with status `ready`.
- [OpenAI Decisions vision](vision.json) selected option 1 with `gpt-6-luna`.
  MCP re-read the window before executing and verified one step. The only
  alternatives were OPEN when green and a wait. CLOSE was never actionable.
- Both reports include the pre- and post-action observations. Times include
  consent checks, local OCR, pointer movement and, for Vision, the network.
- The four authorized clicks included a run interrupted after Saved by
  an overlapping window, the two verified cases above, and a status-only
  API decision. In the last case the plan verified Saved, but the API hint
  did not meet the test's `ready` check. The harness discarded that value.
  No additional click was requested. Earlier checks stopped before input
  on encoding, focus, overlap, OCR, task or destination preconditions.

## Reproduction

Use the repository's capped Windows test job. Build the two binaries with
`scripts/build-windows-mcp.ps1 -Stage` and
`scripts/build-windows-app.ps1 -WithRuntime -NativeDrive`. Compile
`qa/decision-target/Cargo.toml` with `--locked --target-dir build/fixture-target`.
Only after obtaining explicit permission, run the developer test from a
terminal with `bridge/.venv/Scripts/python.exe -I -B -X utf8 qa/check_windows_decision.py`
and one scenario (`builtin`, `vision`, `api` or `timer`). Online tests use the
existing decision key and may incur charges. The timer is a wait-only scenario.
Press Esc in the sample to cancel. No key or screenshot is written to these
reports. Tests and builds ran sequentially under a 10% CPU cap and 1920 MiB
job commit limit. See [resource measurements](jobs.csv).

## Checks for this build

- `npm run typecheck` and `npm run test -- --maxWorkers=1` passed, including
  1,341 UI tests in 31 files.
- `cargo test --locked --manifest-path src-tauri/Cargo.toml --lib --test mcp_mode --test update --test doctor --test voice_setup -- --test-threads=1`
  passed 654 tests across the five targets. The default library run ignored
  six manual checks. A separate filtered run of the two synthetic Windows OCR
  tests passed. The loopback timing probe, two physical voice checks and manual
  voice package comparison were outside this run. Clippy with `-D warnings`
  and rustfmt for the changed Rust files passed. Doc tests found no cases.
- The sample window passed seven tests, including refusal to rearm after
  focus loss and separation of the timer from the click counter. The checked-in
  client prompts at a console for a fresh operator decision. The development
  run relayed explicit operator consent for the bounded plan. No reusable
  grant is stored in the test. An offline check confirmed it rejects unattended
  execution, mixed profiles and unapproved scenarios.
- `python -B -m pytest -q -m "not live" bridge/tests` passed 5,858 tests
  with 204 skipped, 3 deselected, 3 expected failures and 2,791 warnings.
  `python -B -m unittest discover -s scripts/tests` ran 224 with 39 skips.
  Other live providers, voice, non-Windows packaging and unattended desktop
  tests were outside the authorization.
- Windows release path checks, staged runtime imports, license generation
  and zlib NSIS packaging passed. Verified the packaged launcher, all 108
  bridge modules and the desktop executable, allowing the three NSIS marker
  bytes. Installer SHA-256
  `2171e06fd44dca87a09c321ecf6fa3a76ab00cb3929ebd391904ee4482d6247e`.
  Installation and Handoff migration are pending the status-only check.
