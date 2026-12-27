# Window comparisons in the Windows agent

Windows x64, 27 December 2026. The [Rust library](../../native/vision/src/lib.rs)
replaces the comparison routines in the packaged task worker. The
checkout still provides the Pillow implementation. There is no provider,
socket, microphone, capture, desktop application or input in these tests.

## Boundary and scope

The remaining agent decodes the image and passes packed RGB bytes to
a synchronous [adapter](../../bridge/windows/pixels.py). Rust receives
the positions of text lines. When a block overlaps one, Rust returns
the line index so the existing worker can present the reason. The
library has no access to operational controls for a click. The checks
for consent, manual intervention, window identity and cancellation
remain with the existing agent.

The [manifest](../../src-tauri/tauri.windows.conf.json) no longer stages
`appearance.py` or `color_block.py`. It selects the Windows adapter in
place of `pixels.py` and includes one shared `pixel_types.py` for image
decoding and result types. The release overlay also stages the DLL.
The change takes the Python source count from 101 to 100. Comparing the
manifest sources at LF line endings, Python bytes fell from 1,626,077
to 1,617,391. This comparison excludes the interpreter, third-party
packages, installer compression and the desktop executable.

## Fixed comparison

The [runner](../bench_windows_vision.py) reads the original three
implementations from revision `7f2329500681aa61104c88d803ecac4f47bcb840`.
A test directory has only the selected Windows modules and the new
library. The suite checks that imported bridge modules came from this
directory. The earlier [101-module app comparison](iris-package.md)
remains the relevant whole-package baseline.

Each side starts a separate interpreter running the same runner. The
first batch includes the first library load on Windows. Import time is
separate. There are 31 further batches in that interpreter. Each uses
a pair of synthetic 640 × 360 images with one coloured block and one
button. In order the worker checks a 25 × 25 difference, records and
compares the button appearance, checks a proposed block against an
agreement, checks for a change, and locates the unique remaining match.
The measurements include conversion from Pillow to packed pixels and
the result adapter. Every result is checked. Samples exclude model
inference, image decoding, action dispatch and any capture time.
Memory and CPU are for the one Python process with its imports and
buffers. The [job ledger](vision-jobs.csv) separately includes its parent
and the build and test processes. Warm CPU is for 31 batches combined.

| Measure | [Python](vision-before.json) | [Packaged adapter and Rust](vision-after.json) |
|---|---:|---:|
| Import, ms | 54.9324 | 48.9779 |
| First full batch, ms | 39.6097 | 23.1279 |
| Warm batch median, ms | 16.1023 | 5.0826 |
| Warm batch p95, ms | 28.0332 | 9.4202 |
| Warm difference median, ms | 0.1645 | 0.1714 |
| Warm control median, ms | 12.6344 | 0.3015 |
| Warm block checks median, ms | 2.9592 | 4.4164 |
| First batch CPU, ms | 46.875 | 15.625 |
| Warm batch CPU, ms | 437.5 | 156.25 |
| First private bytes | 20148224 | 19263488 |
| Final private bytes | 20414464 | 19267584 |
| Final working set, bytes | 28614656 | 28094464 |
| Peak working set, bytes | 29405184 | 29511680 |
| Peak commit, bytes | 20414464 | 20766720 |

The first and warm combined batch times and CPU fell. The main reduction
came from control comparison. **This is not yet a performance pass.**
The warm block checks and small pixel difference were slower, and peak
commit rose by 352,256 bytes (344 KiB). Peak working set rose by 106,496
bytes. The transitional block adapter still packs a whole RGB frame on
each call. The control check transfers a crop. The raw results do not
isolate the cost of those copies or establish application latency.

## Consistency and coverage

The comparison checks exact pixel counts and bounds, control boxes and
edge bytes, all 48 tone samples, the rounded control scores, each block
result and each refusal (including its code). It compares a block's
spread to seven decimal places and requires identical decisions at the
thresholds. Input images and positions are deterministic. It also checks
for missing native code and the absence of both old Python helpers.

The first run stopped on a control crop mismatch. Collecting the
whole set showed 12 differences in 1,048 comparisons. Pillow 13.0.0
rounds after each BOX pass and takes the vertical pass first if the
height reduction exceeds twice the width reduction. Swapping the axis
order matters on tall controls. The revised code applies that rule
to both tone and shape. The rerun kept every previous check and added
14 around the transition. All **1,062** comparisons passed.

| Operations | Cases |
|---|---:|
| Record a control / compare it | 80 / 151 |
| Check differences in a region or frame | 290 |
| Agree a block | 91 |
| Grow, match, check for change, find and require unique | 90 each |

## Reproduction on a reviewed Windows checkout

Use the Windows guard from `scripts/test_windows.py` for each command,
one at a time. The recorded jobs used a 10% CPU hard cap, 1,920 MiB
aggregate committed memory, one build worker, one test thread and
at least 33 seconds between separate test and build launches. The
[ledger](vision-jobs.csv) retains the two initial compile/lint failures,
the two comparison failures and the initial Linux-only import failure.

1. Use `git archive --format=zip --output=build/vision/ref-7f232950.zip 7f2329500681aa61104c88d803ecac4f47bcb840 bridge/openskydive_bridge/__init__.py bridge/openskydive_bridge/pixels.py bridge/openskydive_bridge/appearance.py bridge/openskydive_bridge/color_block.py`
   after creating the ignored output directory.
2. With `Get-VayunWindowsRustFlags` from `scripts/windows-rustflags.ps1`
   set as `CARGO_ENCODED_RUSTFLAGS`, run
   `cargo build --release --locked --manifest-path native/vision/Cargo.toml --target-dir build/vision`.
   The tested DLL SHA-256 was
   `9ac811a43a3676c6435fda776b587c83aef263c1e5d6c06ea9b3a9bb959b68bf`.
3. With the bridge environment, use
   `python -I -B qa/bench_windows_vision.py validate FOLDER` with a fresh
   identifier. Run the same command separately with `reference`, `native`
   and `suite` in place of `validate`. The test directory in
   `build/vision/FOLDER` contains no personal data. The reference sample
   here used the initial staging directory. The candidate sample used
   the corrected staging directory. The reference source and timed batch
   were unchanged.

## Tests

- `cargo test --locked --manifest-path native/vision/Cargo.toml --target-dir build/vision --lib --release -- --test-threads=1`
  passed 16 tests including malformed buffers and axis order. `cargo clippy`
  with the same manifest and target directory plus `--tests -- -D warnings`
  passed after switching fixed-size iterations to array chunks and fixing
  one test comparison.
- `cargo test --locked --manifest-path src-tauri/Cargo.toml --lib --no-fail-fast -- --test-threads=1`
  passed 830 tests with 22 ignored. `cargo clippy --locked --manifest-path src-tauri/Cargo.toml --tests -- -D warnings`
  passed.
- `python -B -m unittest scripts.tests.test_bundle_runtime_windows scripts.tests.test_runtime_probe_bench scripts.tests.test_compare_windows_runtime scripts.tests.test_windows_limits`
  passed 36 tests. The default Windows Rust suite now includes the vision
  library tests and lint.
- From `bridge`, `python -B -m pytest -q -p no:cacheprovider tests/test_appearance.py tests/test_color_block.py tests/test_color_block_spans.py tests/test_pixel_check.py tests/test_pixels.py tests/test_same_control.py tests/test_watch_area.py tests/test_watch_click.py`
  passed 263 tests. The staged worker passed 238 checks covering all
  those files except the Python-only implementation tests for span
  filling and one Linux-only shell test. The latter failed on import
  in the initial stage because Windows omits `shell_ui.py`. The test
  continues to run in the checkout. Both suites reported deprecation
  warnings from AnyIO, Pillow and dependencies of openJiuwen.

## Windows release staging

`scripts/build-windows-app.ps1 -WithRuntime -NativeDrive` completed the
TypeScript check, Vite build, optimized app build and path check.
All 100 staged Python sources matched their manifest inputs by SHA-256.
The staged vision DLL matched the one exercised by the comparison. At
153,600 bytes the DLL exceeds the reduction in Python source size.
The earlier staged 101-module tree held 1,654,974 Python bytes and the
100-module tree held 1,644,349 bytes using local line endings. The
prior desktop executable was 14,029,312 bytes and the current one is
14,115,840. The previous staging run predates other changes on the
branch, so this difference cannot be attributed to the image logic alone.
The new app SHA-256 is
`23964d6f06700560633a41c22416435107d8258e11829edfd8ff08c1d249523d`.

The packaged interpreter ran `python -B -s scripts/check_runtime.py`
with `PYTHONPATH` set to that build's bridge and
`VAYUN_CHECK_SCREEN_STREAM=1`. It verified the vision adapter and ABI,
agent runtime and voice packages. One screen stream helper invocation
used `--list-displays`. It only enumerated display geometry. The
desktop application and MCP client were never launched.

`python -I -B qa/compare_windows_runtime.py --before INSTALLED --after STAGED`
reported [513,444,569 → 512,978,301 uncompressed bytes](vision-size.json).
The build is 466,268 bytes smaller than the installed release and
229,503 bytes larger than the earlier 101-module staging result.
It shares the same MCP launcher. These figures cover all measured
components, including earlier runtime pruning.

The run used targeted Windows suites. The POSIX `scripts/test.sh` wrapper was omitted.
Unrelated Python, scripts and UI suites were not rerun. The main
executable integration suites (`mcp_mode`, `doctor`, `update`,
`voice_setup`) and ignored app benchmarks were left out to avoid
repeated executable launches. No live model or desktop input test,
NSIS install, update or clean-VM run was performed. The offline
results and package checks do not establish end-to-end performance.
The current installation stays in place.
