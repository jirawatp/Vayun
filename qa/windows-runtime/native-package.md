# Native Windows development package, 28 December 2026

**Hold installation.** The isolated directory has no Python runtime. Production
feature parity and clean Windows qualification remain open. The new desktop
executable takes longer to open as an MCP server process.
Agent Drive still shows slower warm dispatch, higher peak commit and a longer close.

## Package and doctor

Compare the [previous desktop inventory](desktop-size.json) with the
[new package and diagnostic results](native-package-files.json).
The initial stage preceded a lint-only change to F8 dialog packing.
The final stage includes the audio allocation change at `be40e1c1`. The installer and normal
release files were preserved. The package contains the WebView application,
the separate Rust MCP launcher, two Rust adapters, provider catalogue,
Windows driver payload, speech libraries, screen stream helper and notices.

| Package measure | Previous development desktop | Initial stage | Final stage |
|---|---:|---:|---:|
| Total bytes | 444,642,201 | 45,537,736 | 45,568,968 |
| vayun.exe bytes | 14,238,720 | 14,222,848 | 14,254,080 |
| Bundled Python runtime bytes | 397,484,087 | 0 | 0 |
| First-party Python modules | 98 | 0 | 0 |

The independent file audit compared every staged path, byte count and
SHA-256 against the expected inputs. The audit rejects unexpected files, links,
a substituted executable, missing notices and Python artifacts. The
`--doctor --json` run used an empty profile, system-only PATH and no ping.
The model, key requirement and package checks returned OK. The optional
GUI-Actor locator and cloud voice returned warnings. No desktop interaction,
speech model loading, external model call or clean VM was involved.

## MCP Drive

[Before and initial measurements](native-package-mcp.json) and [final measurements](native-package-final.json) come
from `qa/bench_native_runtime.py` using the existing `profile_mcp_calls`
fixture on the same Windows host. Each build used one new `vayun.exe --mcp`
process with Drive tools and a simulated app, followed by 96 reconnects
and 24 batches containing a total of 720 status reads. The package doctor
started separately, over 40 seconds after the candidate benchmark ended.
All three runs ended without tracked processes, threads or handles. The
benchmark runner itself uses a checkout Python environment.

| Measure | Before | Initial stage | Final stage |
|---|---:|---:|---:|
| Creation, one sample (ms) | 3,067.7747 | 4,519.8330 | 4,555.7406 |
| Discovery after creation (ms) | 23.5168 | 15.2239 | 13.73440 |
| Startup (ms) | 3,091.2915 | 4,535.0569 | 4,569.4750 |
| First operation (ms) | 5.7068 | 2.2555 | 2.28640 |
| Startup through first operation (ms) | 3,096.9983 | 4,537.3124 | 4,571.7614 |
| Reconnect median (ms) | 1.8700 | 1.3855 | 1.39795 |
| Reconnect p95 (ms) | 3.2862 | 1.9625 | 1.94460 |
| Warm status median (ms) | 0.0928 | 0.0943 | 0.08495 |
| Warm status p95 (ms) | 0.2608 | 0.1722 | 0.14530 |
| Close, one sample (ms) | 5.1123 | 4.8588 | 4.88390 |
| CPU time through last batch (ms) | 187.500 | 62.500 | 171.875 |
| CPU time at discovery (ms) | 0 | 15.625 | 15.625 |
| Peak private commit (bytes) | 2,039,808 | 2,043,904 | 2,043,904 |
| Peak working set (bytes) | 10,747,904 | 10,719,232 | 10,756,096 |
| Processes / threads / handles at last batch | 1 / 7 / 143 | 1 / 7 / 143 | 1 / 7 / 143 |
| Python / console processes observed | 0 / 0 | 0 / 0 | 0 / 0 |

Treat these samples as diagnostics. A fresh client is a process cold start.
OS caches were left intact. Process creation accounts for most of the startup
difference. No cause such as antivirus was established. Each build was measured once. The final build was measured after the separate
Agent tests. Both development runs are included. There was no repeated launch loop,
best-of selection or outlier removal. These results do not establish end-to-end
desktop latency, a memory leak, live action performance or a release pass.

## Agent Drive

[Raw timings and Windows counters](native-package-agent.json) cover the actual
in-process Agent, using the existing `qa/bench_quiet_drive.py --rust`
workload on both release test hosts. The saved profile has early start on,
a silent MCP request and no live microphone. The host supplies a synthetic
task, rejects another task while busy, stops the first and checks the event
sequence. This workload never opens a desktop driver. It measures dispatch,
ownership and shutdown separately from the MCP client transport.

The first host verification stopped before launching a process because the
old quiet-drive receipt was stale. The same Cargo output path had been reused
for the later pre-migration release host. Its SHA-256 was verified against the
separate `mcp-dry-release` build receipt from 07:15. Each host ran this
benchmark once, separated by the new release compilation and cooldowns.
Both use the same native Drive selection. The new host also compiles the
isolated runtime and omits the audio queue on MCP workers.

| Measure | Prior host | New host |
|---|---:|---:|
| First task (ms) | 0.5268 | 0.4789 |
| 30 warm tasks, median (ms) | 0.0586 | 0.07115 |
| 30 warm tasks, p95 (ms) | 0.1075 | 0.1186 |
| Host creation (ms) | 25,549.7500 | 30,221.6224 |
| Host ready (ms) | 25,587.8578 | 30,256.6231 |
| Host close (ms) | 4.7568 | 4.9186 |
| CPU through idle (ms) | 46.875 | 46.875 |
| Peak commit (bytes) | 3,473,408 | 3,477,504 |
| Peak working set (bytes) | 19,226,624 | 19,161,088 |
| Idle processes including one console / threads / handles | 2 / 9 / 232 | 2 / 9 / 232 |
| Started / busy refusals / stopped | 31 / 31 / 31 | 31 / 31 / 31 |
| Python processes / surviving processes | 0 / 0 | 0 / 0 |

Host creation includes loading a Windows libtest executable. Those seconds
do not estimate the desktop startup time. Measured CPU increments during
the short tasks were below Windows counter resolution. The cold task improved,
while median and tail latency, shutdown and peak committed bytes regressed.

## Verification and limits

The [job receipts](native-package-jobs.csv) cover sequential Windows Job
Objects with the processor hard cap set to 10%, a combined 1,920 MiB commit
limit, a single Cargo job and a single Rust test thread. CPU seconds in the
CSV accumulate across cores. They are not the hard-cap percentage. The
guard sampled headroom before launching each group. The largest observed
aggregate commit was 1,839.1 MiB. The receipts include earlier failed checks.
The shell-backed exit test timed out on a build that cannot run shell workers.
It now drives a fatal native transport frame and retains the original
restoration assertions. The two lint failures were corrected. The stale
quiet-drive receipt stopped a launch before the measured comparison.

| Check | Outcome |
|---|---|
| `cargo test --locked --offline --lib` on the Windows default profile | 916 passed, 27 ignored |
| Same command with `--features native-runtime` | 922 passed, 22 ignored before the final audio allocation change |
| Release library test host with `--features native-runtime`, including the final change | 924 passed, 22 ignored |
| `cargo clippy --locked --offline --tests -- -D warnings` in both profiles | Passed |
| `scripts.tests.test_native_runtime` and three targeted Windows runner checks | 7 passed |
| `scripts/build-windows-native-runtime.ps1 -UseReleaseCache`, repeat audit with `-AuditOnly` | 17 files in each native stage |
| `qa/check_native_runtime.py` with empty Demo profile | Healthy package, two capability warnings |

Rust commands use `src-tauri/Cargo.toml`. The release host used
`cargo test --release --config src-tauri/native-release.toml --no-run`,
followed by direct serial execution of the verified libtest host. The full
`scripts/test.sh` matrix was not run. No frontend, Python bridge source,
workflows, standalone vision library or Linux/macOS changes were made.
TypeScript, Vitest, full Python and build-script suites, separate vision
crate tests, Linux Xvfb replays, macOS tests and workflow checks were omitted.
The other ignored stress, replay, recording and device tests stayed off.
No personal windows, microphone, real model calls, live input, update or
installer were exercised. No clean Windows VM was available. The isolated
directory and empty profile cannot certify a Python-free Windows installation.
