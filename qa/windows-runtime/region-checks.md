# Windows control and area checks

27 December 2026, x64 Windows. The Windows agent uses
[one adapter](../../bridge/windows/same_control.py) for checks on the
approved control and its surroundings. This replaces comparison code in
two Python modules with the existing in-process Rust library. The Windows
manifest now lists 99 Python source files. The checkout retains the
reference implementations for other platforms. The general agent, image
decoder and parts of the speech stack still require Python.

## What stays local

The checks consume RGB data, rectangles and normalized OCR labels from a
previously authorized observation. The adapter supplies both case-folded
and number-masked strings under the worker's Unicode rules. Rust checks
the point, overlap, text, row and window before the appearance check.
Area mode groups adjacent changed blocks and checks for new words.
Warnings use the worker's own line by index. The library cannot request
a capture, consent or input. ABI version 2 is required. Missing symbols
or invalid observation sizes stop the check. See [privacy](../../docs/privacy.md#windows-pixel-library).

## Measurement

The [runner](../bench_windows_guards.py) loads the earlier packaged worker
at `51019759485745e8127bdd62d2ed5a175c1d8bde` and the candidate in separate
processes for timing. Both use a native appearance check. A batch checks
a button with a changing counter, a changed button label, two grids,
the area around and over a proposed target, a steady comparison and new
text. The same two synthetic 640 × 384 images are prepared outside the
timed loop. The first batch includes lazy imports and DLL loading. Module
import time is separate. There are 31 warm batches in the same process.
CPU is Windows process time for the first batch or all 31 warm batches,
including validation. The counters are coarse. Memory includes imports
and buffers in this worker. These figures exclude capture, real OCR,
action dispatch and model latency. They do not measure whole-app startup.

| Metric | [Earlier package](region-before.json) | [New package](region-after.json) |
|---|---:|---:|
| Import, ms | 96.2446 | 15.051 |
| First batch, ms | 37.0531 | 85.0939 |
| Warm median, ms | 1.4318 | 2.1705 |
| Warm p95, ms | 2.0077 | 3.1134 |
| Warm control median, ms | 0.2103 | 0.2853 |
| Warm area median, ms | 1.2015 | 1.7792 |
| Warm text median, ms | 0.0229 | 0.0596 |
| First batch CPU, ms | 15.625 | 93.75 |
| Warm CPU, ms | 62.5 | 62.5 |
| First private bytes | 23621632 | 22749184 |
| Final private bytes | 22421504 | 22749184 |
| Final working set, bytes | 33050624 | 33501184 |
| Peak working set, bytes | 34222080 | 35102720 |
| Peak commit, bytes | 23814144 | 24768512 |

**Performance gate remains open.** Import time fell by 81.19 ms in this
pair. The first check took 48.04 ms longer. In particular, some imports
now happen when the worker first uses the control check. Import plus
first batch measured 133.30 → 100.14 ms in these two processes. One
process per version cannot establish a reliable startup improvement.
Warm median and p95 rose. The area comparison accounts for most of the
additional warm time. The adapter currently packs two complete frames
and marshals text for each batch. Their individual costs were not
isolated. Warm CPU was unchanged at the counter's resolution. Peak
commit rose by 954,368 bytes (932 KiB) and peak working set by 880,640
bytes. These short-run peaks cannot establish whether there is a leak.
No update is approved by these results.

## Reproduction and coverage

Run each job in the Windows job object from `scripts/test_windows.py`.
The [job ledger](region-jobs.csv) records a 10% CPU cap, 1,920 MiB aggregate
commit limit, one build worker and one test thread. Separate jobs were
spaced out. Within grouped jobs the Rust commands and Python checks ran
serially with 20 seconds between phases.

1. Keep the earlier `bridge/openskydive_bridge` directory under
   `build/vision/guardbase/openskydive_bridge`, including its exact
   version 1 DLL. The [previous run](vision-library.md) gives the build
   settings, DLL hash and command to prepare the older pixel reference
   archive. Use a clean working directory for each new comparison. Take
   the baseline with `python -I -B qa/bench_windows_guards.py before guardbase`.
2. Set `CARGO_ENCODED_RUSTFLAGS` using `Get-VayunWindowsRustFlags`.
   Run `cargo build --locked --release --offline --manifest-path native/vision/Cargo.toml --target-dir build/vision`.
   The same manifest and target directory apply to the library tests and lint.
3. Run `python -I -B qa/bench_windows_guards.py validate FOLDER` with
   a fresh identifier. This stages just the Windows manifest files, the
   matching library and the separate legacy pixel fixtures. Run
   `python -I -B qa/bench_windows_vision.py suite FOLDER` and
   `python -I -B qa/bench_windows_vision.py parity FOLDER`. Use
   `python -I -B qa/bench_windows_guards.py after FOLDER` for timing.

The new cases use deterministic images and text. They cover small and
tall crops, overlays, changes to size and position, approximate OCR,
Thai and CJK text, superscript digits, new prompts, title-bar corners,
scores and refusal messages. When two distinct patches both cover enough
of the target to stop a click, the original set iteration may describe
either. The new warning reports the first one in row order. Both must
stop. Oversize input and inconsistent buffer lengths must be rejected.

- The new [comparison runner](../bench_windows_guards.py) passed 1,469
  checks. That includes 12 grid comparisons, 720 checks for block counts
  and overlays, two multi-cover checks, 200 new-text and placement cases,
  360 corner and contact checks, 170 control cases and five rejection
  tests. The candidate DLL SHA-256 was
  `9251fe25d877d51d7cdffca1d20ee9481ca6ec09a538f00b4ca2c7383f30bec5`.
- `cargo test --locked --lib --release -- --test-threads=1` passed
  32 tests. A new regression test first reproduced a 0.5625 overlap
  score on an inverted OCR rectangle. The intersection now checks each
  axis separately and returns zero. Both versions stopped the click.
  `cargo clippy --locked --tests -- -D warnings` passed after changes to
  iteration over arrays in the grid tests.
- From `bridge`, `python -B -m pytest -q -p no:cacheprovider` passed
  263 tests across `test_appearance`, `test_color_block`,
  `test_color_block_spans`, `test_pixel_check`, `test_pixels`,
  `test_same_control`, `test_watch_area` and `test_watch_click`.
- `python -B -m unittest` passed 40 tests under `scripts.tests` in
  `test_bundle_runtime_windows`, `test_runtime_probe_bench`,
  `test_compare_windows_runtime` and `test_windows_limits`.
- The staged worker passed 238 tests with four dependency warnings.
  The source suite above covers one Linux test requiring `shell_ui`
  and the tests targeting the Python-only block traversal code.
  All 1,062 previous image comparisons passed again with zero mismatches.
- `cargo test --locked --manifest-path src-tauri/Cargo.toml --lib --no-fail-fast -- --test-threads=1`
  passed 830 tests with 22 ignored.
  `cargo clippy --locked --manifest-path src-tauri/Cargo.toml --tests -- -D warnings`
  passed.

## Windows release staging

`scripts/build-windows-app.ps1 -WithRuntime -NativeDrive` passed the
TypeScript, Vite, optimized release and path checks. All 99 Python sources
matched the manifest inputs by SHA-256. The library hash matched the DLL
tested above. The desktop executable remained 14,115,840 bytes with SHA-256
`b92d59000932a635add1c377ffa5088bd8be577ac76dd6390f079990eb2d9bff`.
The staged bridge had 1,635,519 Python bytes, previously 1,644,349.
The vision library grew from 153,600 to 243,712 bytes. File sizes use local
line endings and precede installer compression.

The packaged interpreter ran `python -B -s scripts/check_runtime.py` with
`PYTHONPATH` set to the staged bridge and `VAYUN_CHECK_SCREEN_STREAM=1`.
Both Windows adapters loaded from that directory. The checker validated
the agent and voice imports and enumerated display geometry once using
the stream helper's `--list-displays`. It did not start a session.

`python -I -B qa/compare_windows_runtime.py --before INSTALLED --after STAGED`
reported [513,444,569 → 513,059,583 uncompressed bytes](region-size.json).
The candidate is 384,986 bytes smaller than the installed build and 81,282
bytes larger than the [preceding build](vision-size.json). The largest
job committed 1,608.7 MiB. The two initial failures in the ledger are
the Clippy warning and the inverted OCR regression described above.

## Limits

Only targeted Windows checks ran. The POSIX `scripts/test.sh` wrapper,
Linux Xvfb replays and platform-specific CI jobs were outside this
Windows environment. Other bridge and scripts suites and Vitest were
not repeated for this change. Executable integration suites for MCP,
updates, doctor and voice setup, and the ignored benchmarks, were left
out to avoid repeated application launches. There was no capture, user
input, live model call, clean-VM validation, installer build or update.
The earlier control baseline is the preceding development build. The
installed release is used for file-size comparison. Full release gates,
including repeated cold starts, idle, stop, reconnect, longer memory
runs, disk I/O, network, handle and GPU counters against both accepted
baselines, remain for final tuning. The existing installation stays in place.
