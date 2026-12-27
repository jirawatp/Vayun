# Speaking during a reply on Windows

**Warm operations were faster in all four groups. The performance gate
remains open.** Launching the speech worker and completing the first
trial took 3.29 seconds, up from 1.32 seconds. Cold CPU time and private
memory also increased.

The [Rust playback controller](../../native/speech/src/overlap.rs) tracks
how much audible speech remains in the queue. When the user starts
speaking, it can lower the volume while the recognizer checks for a
stop word or a short acknowledgment. An acknowledgment cannot approve
input or resume a paused task. The [live session](../../bridge/openskydive_bridge/live_voice.py)
still controls the microphone, transport, task and active question.

The Windows package omits `voice_overlap.py`. The existing
[speech adapter](../../bridge/windows/speech_detect.py) now lends each
session's playback state to the [Rust library](../../native/speech/src/playback_abi.rs)
for one synchronous call at a time. The library also measures the last
20 ms of microphone audio and checks whether a short command should
stay local. Voice sharing follows the [existing settings](../../docs/privacy.md).

## Measurement

The [offline benchmark](../bench_voice_playback.py) measured the staged
Windows package at `6d4a38d0`, then the new development package with the
same embedded Python interpreter. The earlier package already used
Rust for RMS and spoken command checks. The comparison isolates the
workloads affected by the playback change.

Each version ran in one fresh isolated process. After the ready signal,
the worker completed one cold trial and 30 warm trials in the same
process. Each trial ran four groups in order.

* **Reduce volume** starts an audible reply and lowers the volume of
  16 packets of 200 ms each. The expected bytes cover negative samples
  with remainders and the lowest signed 16-bit value.
* **Silent packets** processes 16 silent packets of the same size.
* **Microphone levels** checks 60 blocks with loud preroll and six final
  levels around the two speech thresholds.
* **Interruption decisions** checks 48 cases including stop words, quiet
  noise, short acknowledgments and the 600 ms boundary.

The worker checked all 140 results after timing each group. The
[monitor](../bench_speech.py) verified matching fingerprints for both
versions. Times below cover whole groups. The warm p95 is the 29th of
30 sorted measurements. First use can include library loading.

### Startup and operation timings

| Worker timing (ms) | [Before](play-before.json) | [After](play-after.json) |
|---|---:|---:|
| Create process | 14.2146 | 82.1689 |
| Launch to ready | 1,302.1696 | 2,786.9524 |
| Launch to first completed trial | 1,319.3663 | 3,291.6879 |
| Close and check exit | 579.33 | 588.82 |

| Group (ms) | First before | First after | Warm median before | Warm median after | Warm p95 before | Warm p95 after |
|---|---:|---:|---:|---:|---:|---:|
| Reduce volume | 8.16520 | 18.59460 | 11.10005 | 0.10835 | 17.82920 | 0.29070 |
| Silent packets | 5.06550 | 0.08420 | 6.31515 | 0.07600 | 532.38590 | 0.13110 |
| Microphone levels | 1.76450 | 0.12730 | 0.12045 | 0.11695 | 0.18550 | 0.14840 |
| Interruption decisions | 0.94940 | 484.81110 | 0.67420 | 0.36655 | 1.40110 | 0.52770 |

Warm medians fell by 99.02% for volume reduction, 98.80% for silence,
2.91% for level checks and 45.63% for interruption decisions. Six of
the original 30 silent groups took more than 500 ms. These outliers
contributed to the large difference in warm wall time.

The first trial finished 1,972.32 ms later relative to process launch.
The ready signal accounted for 1,484.78 ms of that difference. Within
the first trial, interruption decisions took 484.81 ms, up from
0.95 ms. Shutdown took 9.49 ms longer.

### Worker resource use

The monitor sampled the worker and its console child at the end of
each phase. Wall time covers the phase, including validation and pipe
communication. Cold CPU includes startup. Warm CPU measures the
increase over all 30 warm trials. The peak rows sum individual
process peaks, which may occur at different times. I/O counters
accumulate from launch.

| Metric | Cold before | Cold after | Warm before | Warm after |
|---|---:|---:|---:|---:|
| Trial wall time (ms) | 16.8983 | 504.3765 | 4,156.8938 | 23.8064 |
| CPU time (ms) | 281.25 | 406.25 | 500 | 31.25 |
| Private memory (bytes) | 20,074,496 | 20,373,504 | 20,606,976 | 20,373,504 |
| Working set (bytes) | 36,417,536 | 36,298,752 | 36,577,280 | 36,380,672 |
| Sum of peak commits (bytes) | 20,164,608 | 20,463,616 | 20,606,976 | 20,463,616 |
| Sum of peak working sets (bytes) | 36,417,536 | 36,298,752 | 36,577,280 | 36,380,672 |
| Cumulative reads (bytes) | 2,920,934 | 2,964,131 | 2,920,939 | 2,964,136 |
| Cumulative writes (bytes) | 455 | 456 | 1,786 | 1,658 |
| Processes | 2 | 2 | 2 | 2 |
| Threads | 7 | 7 | 7 | 7 |
| Handles | 249 | 249 | 249 | 249 |

Warm CPU fell from 500 to 31.25 ms. Warm private memory fell by
233,472 bytes and working set by 196,608 bytes. Cold CPU increased
by 125 ms and cold private memory by 299,008 bytes. Both snapshots
showed 43,197 more bytes read in the new worker. Neither run left
a process behind.

These are synthetic measurements with no live microphone, desktop
input, transcription model or provider calls. They do not measure
Vayun desktop startup or end-to-end MCP latency. One fresh process
per version cannot establish a startup distribution, rule out a
long-term leak or separate scheduling and scanning effects from
library and interpreter work. Windows CPU counters have limited
resolution.

## Uncompressed Windows package

The [file comparison](play-size.json) uses installed `07b38d43` as its
baseline. Compared with the [previous development package](words-size.json),
the stage grew by 10,988 bytes to 505,075,409 bytes. The 98 first-party
Python modules total 1,607,651 bytes, an increase of 748 bytes because
the speech adapter grew. The speech DLL grew from 314,368 to 324,608
bytes. The desktop executable stayed at 14,127,104 bytes. The Windows
application still requires the interpreter.

## Checks and reproduction

The [Windows guard](../../scripts/test_windows.py) limited each process tree
to 10% CPU and 1,920 MiB of committed memory. [The job log](play-jobs.csv)
records a maximum of 1,608.9 MiB. Jobs ran serially with a cooldown,
one Cargo worker and one Rust test thread. The staged executable and DLL
hashes were checked again before resuming the remaining tests.

1. Run `python -I -B qa/bench_voice_playback.py reference --out build/voice-playback/before.json`
   with the previous package staged. Keep the same monitor, trial counts
   and constraints for both versions. Use fresh output paths.
2. For `native/speech/Cargo.toml`, set `CARGO_TARGET_DIR=build/speech`,
   use the Windows path remapping flags and point `VAYUN_TEST_SPEECH_DLL`
   at the bundled Sherpa C API DLL. `cargo fmt`,
   `cargo test --locked --lib -- --test-threads=1 --include-ignored --skip sherpa::tests::pinned_models_can_process_synthetic_silence_and_restart`,
   `cargo clippy --locked --tests -- -D warnings` and
   `cargo build --locked --release` passed. There were 42 passing tests
   and one filtered trial that requires speech models.
3. `build/runtime/python.exe -I -B -S qa/check_voice_playback.py --fixture`
   ran with copies of the release DLL and three Windows adapters under
   `build/voice-playback/candidate`. The script checks each file against
   its source before loading it.
4. `unittest` ran the six `scripts.tests` modules
   `test_prepare_windows_speech`, `test_bundle_runtime_windows`,
   `test_compare_windows_runtime`, `test_runtime_probe_bench`,
   `test_prepare_windows_driver` and `test_windows_limits`. The first
   attempt detected a remaining import of the retired module. After
   moving the live session import to the adapter, all 70 passed.
5. For `src-tauri/Cargo.toml`,
   `cargo test --locked --lib --no-fail-fast -- --test-threads=1`
   passed 856 and ignored 23. `cargo clippy --locked --tests -- -D warnings`
   passed.
6. `scripts/build-windows-app.ps1 -WithRuntime -NativeDrive` built the
   app with the existing offline runtime and checked the driver, speech
   libraries and release paths. The 98 Python source hashes matched the
   manifest inputs. The vision and speech library hashes matched the
   tested binaries.
7. `python -I -B qa/bench_voice_playback.py rust --out build/voice-playback/after.json`
   passed the same 140 checks per trial. The staged interpreter ran
   `-I -B -S qa/check_voice_playback.py`. Both fixture and staged
   runs matched 181 PCM cases, 220 phrase and duration pairs, and
   2,625 interleaved transitions including 572 packets and 149 cuts.
8. Development Python ran `-I -B qa/check_voice_sessions.py`. The
   31 offline modules against the staged package passed 1,149 tests.
   With `--checkout`, 32 modules passed 1,158 and skipped two
   model-dependent cases. The socket guard allows only connections to
   listening loopback sockets owned by the test process.
9. Staged Python ran `-I -B -S qa/check_native_speech.py`. The pinned
   libraries, idle constructor, detection edges, teardown and missing
   model guard passed. `-B -s scripts/check_runtime.py` reported the
   standalone driver, runtime, package imports and screen stream helper
   ready. `qa/compare_windows_runtime.py` compared the installed files
   with staging without running the installed app.

The focused Windows suites above replace the POSIX `scripts/test.sh`
wrapper here. Unrelated bridge and script tests, Vitest, Linux replays,
macOS WebKit and workflow checks were outside these changes. The UI
compiled during staging. The separate executable suites `mcp_mode`,
`update`, `doctor` and `voice_setup` were excluded to avoid repeated
launches. No installer, fresh VM, device, live provider, real input or
speech model trial was run. No upgrade was performed.
