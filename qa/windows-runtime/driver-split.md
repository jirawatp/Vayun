# Standalone Windows driver

27 December 2026, x64 Windows. The Rust driver client now finds and
checks the Windows helper independently of Python. Both adapters use
one [six-file package](../../src-tauri/tauri.driver-win.conf.json).
The C# binaries are unchanged. The [build step](../../scripts/prepare_windows_driver.py)
still obtains them from the pinned SDK wheel and adapts its private copy
of the Python path resolver. The full desktop application still needs
Python for other tasks.

## Scope of the comparison

The baseline is the release staging tree from
`cad4eaead07d6066f8dc13caca74f2a2b59909fb`. The app SHA-256 was
`b92d59000932a635add1c377ffa5088bd8be577ac76dd6390f079990eb2d9bff`.
The [runner](../bench_driver_pipe.py) uses a private profile, an empty
search path and absolute, reviewed executable paths. The Rust process
runs only `--native-bridge --probe-driver`. The SDK comparison uses the
same driver path explicitly. The runtime checks verify the SDK's default
resolver independently. Each adapter starts once per sample, performs
one initial read and then 30 warm reads. Every read has an empty target,
one begin and one finish. The driver is opened with global input disabled.
There is no inspection, screen capture, model, key, click or typing.
The protocol can have two processes from the same driver binary.
The test rejects orphaned processes after shutdown.

Each side uses one launch so the cold readings are individual observations.
They include process and pipe startup and can vary with Windows file
caching and scanning. Warm statistics exclude the initial read and
process snapshots. Memory, CPU and I/O samples are sums over the adapter
and its children. The sum of per-process peaks is an upper bound, not
necessarily concurrent usage. CPU counters have limited resolution.
The Python harness that takes the samples is outside those totals but
inside the [guarded job](split-jobs.csv).

| Metric | Rust before | Rust after | SDK before | SDK after |
|---|---:|---:|---:|---:|
| Ready, ms | 2758.8101 | 2663.3652 | 656.259 | 654.4448 |
| First read, ms | 33.6834 | 31.8874 | 34.9532 | 34.3573 |
| Warm median, ms | 0.7113 | 0.68825 | 1.1209 | 0.95695 |
| Warm p95, ms | 0.8664 | 0.9516 | 1.6232 | 1.2579 |
| Adapter shutdown, ms | 7.4838 | 7.0367 | 94.672 | 78.2788 |
| Confirmed tree shutdown, ms | 20.6678 | 18.0135 | 107.2901 | 90.4199 |
| CPU through warm reads, ms | 500 | 531.25 | 953.125 | 984.375 |
| Ready private bytes | 55140352 | 55447552 | 81371136 | 81899520 |
| Warm private bytes | 58777600 | 59097088 | 85086208 | 85606400 |
| Working set, bytes | 98824192 | 99205120 | 134406144 | 134623232 |
| Sum of peak commit, bytes | 59846656 | 60166144 | 86126592 | 86667264 |
| Read bytes | 381193 | 1439905 | 5911875 | 5909041 |
| Write bytes | 63264 | 63264 | 63517 | 63517 |
| Threads | 47 | 47 | 52 | 52 |
| Handles | 1016 | 1016 | 1147 | 1147 |
| Processes | 5 | 5 | 6 | 6 |

[Rust before](split-before-rust.json) and [after](split-after-rust.json)
and [SDK before](split-before-python.json) and [after](split-after-python.json)
include every timed read and three process snapshots.

**Performance gate remains open.** The Rust median and ready time fell
in this pair, but p95 rose by 0.0852 ms and the slowest read rose from
1.0323 to 1.1076 ms. Rust warm CPU fell from 78.125 to 46.875 ms,
while CPU through readiness rose from 390.625 to 453.125 ms.
Its private bytes after warm reads rose by 319,488 (312 KiB).
The Rust process tree read 1,058,712 more bytes. The new integrity check
reads four binaries on each launch, outside the warm operation loop.
The SDK's median and p95 fell, but its warm CPU and memory increased.
The data cannot isolate changes caused by system caching or scanning.
No installation follows from these results.

## Isolated driver check

In the [separate run](split-after-standalone.json) the temporary app
folder held `vayun.exe` and just the six files in `bridge/windows-driver`.
It had no Python runtime, bridge modules or virtual environment. The OS
still had its normal libraries and .NET runtime. The adapter and driver
completed 31 empty reads with one connection. All three process samples
had zero Python children. No processes remained at shutdown. The external
benchmark harness itself used Python. The isolated reading of 889.8687 ms
to ready and a 0.7218 ms warm median used a different location after the
ordinary comparison. It is a functional check and cannot replace the
paired measurements.

## Packaged size and resources

The [size comparison](split-size.json) reports 512,986,705 bytes
uncompressed, down 72,878 from the [preceding build](region-size.json)
and 457,864 from the installed release. The 99 first-party Python modules
are unchanged in size. The SDK source and its single bytecode file shrank
by 10,414 bytes together. The release executable shrank by 62,464 bytes
to 14,053,376. The app SHA-256 is
`2eb644cfcf399511badb78ce71d8be3786f2caaba509a989919e5cc9654d7f7a`.
Both the packaged and build-input helper sets matched by SHA-256.
This checks internal consistency, not the publisher's identity.
All 99 staged source hashes and the previously tested vision DLL matched.
The build and runtime checks passed. The largest job was the first
Rust test and lint group at 1,851.6 MiB committed. The final release
build reached 1,607.1 MiB.

## Build and test details

Use the Windows job in `scripts/test_windows.py` for each step. The
[ledger](split-jobs.csv) records 10% CPU and a 1,920 MiB aggregate
commit limit, one build worker and one test thread. Test groups and
driver launches were paced. All samples run locally.

1. With a reviewed previous build, use
   `python -I -B qa/bench_driver_pipe.py --rust src-tauri/target/release/vayun.exe`,
   then `python -I -B qa/bench_driver_pipe.py --python` in a separate job.
   Keep the two raw JSON files before rebuilding. Repeat the same pair
   after the build. Use the runner from the matching revision for each
   layout. The normal comparison changed only the path to the driver.
2. A new runtime is prepared by `scripts/bundle-runtime.ps1`. This run
   used the existing pinned build input and its original resolver. It ran
   `build/runtime/python.exe -I -B scripts/prepare_windows_driver.py prepare`
   on that private build tree. Both the source and its unchecked-hash
   bytecode changed together. It did not recompile the SDK wheel or the
   C# executables. The packaged SDK now uses the same four verified
   binaries as the Rust worker and retains the reader availability check.
   No change was made to the development environment's driver.
3. `cargo test --locked --manifest-path src-tauri/Cargo.toml --lib --no-fail-fast -- --test-threads=1`
   passed 839 tests and ignored 22. The first set passed 838 tests.
   `cargo clippy --locked --manifest-path src-tauri/Cargo.toml --tests -- -D warnings`
   passed. `python -B -m unittest` passed 59 tests in `scripts.tests`
   across `test_prepare_windows_driver`, `test_bundle_runtime_windows`,
   `test_runtime_probe_bench`, `test_compare_windows_runtime` and
   `test_windows_limits`. The first set passed 51 tests.
4. `scripts/build-windows-app.ps1 -WithRuntime -NativeDrive` runs the
   pre-staging and post-staging driver checks, TypeScript, Vite, the
   optimized Rust build and the Windows binary path check. The runtime
   check uses the staged interpreter with `python -B -s scripts/check_runtime.py`,
   `PYTHONPATH` set to the corresponding bridge and
   `VAYUN_CHECK_SCREEN_STREAM=1`. It checks the SDK-selected executable,
   agent and voice imports and one display geometry query.
5. For a separate minimal layout, pass `--standalone` with the Rust
   command above. The temporary test directory supplies only the
   executable and six files from the dedicated driver package.
   `python -I -B qa/compare_windows_runtime.py --before INSTALLED --after STAGED`
   accounts for the six files once across both locations.

## Incremental builds

The first staging attempt stopped on two existing cache directories in
the older helper working directory. A separate Rust regression test then
reproduced the refusal. On a development rebuild the packager preserves
these two cache directories outside the application. In a running app,
the checker skips only real directories named `%SystemDrive%` and
`NVIDIA Corporation` at the binary directory, without reading their
contents. Files or links with those names, missing or extra executables,
a duplicate SDK package and mismatched manifests still fail. An in-place
upgrade removes the six old files individually and may retain empty
directories. The installed baseline can have those remnants. New package
inputs and the build output must have only the dedicated layout.

## Remaining validation

The full Windows package still ships CPython for other routes. This
driver probe does not exercise the GUI, model, live desktop, capture,
input, stop while executing a real action, update or a clean VM.
No installer was built or run. The POSIX test wrapper, Linux Xvfb and
workflow checks were outside this Windows change. Unrelated bridge and
build script tests and Vitest were not repeated. The executable suites
for MCP, updates, doctor and voice setup, plus ignored in-app benchmarks,
were omitted to avoid repeated program launches. The complete release
gates still require matched repetitions, including stop, reconnect,
idle, GPU, network and extended memory use on the accepted baselines.
