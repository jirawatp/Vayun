# Windows speech libraries outside the interpreter

The two x64 libraries used by the [Rust loader](../../native/speech/src/loader.rs)
now ship in `bridge/windows-speech/lib`. The full Windows build
[stages](../../scripts/prepare_windows_speech.py) each library under
`build/windows-speech/lib` and uses a dedicated [Tauri mapping](../../src-tauri/tauri.speech-libs-win.conf.json).
The installer removes just the two former DLL paths in addition to
the existing cleanup. The development check does not run the installer.

The build checks both generated trees and the archive destinations
before moving anything. It checks digests, rejects unknown entries,
redirects and hard-linked DLLs, and can finish a verified partial move.
A repeat check reads the result without repairing it. Both copies of
the old package directory must be absent in staging. The wheel
metadata and license inventory stay in place.

| File | Bytes | SHA-256 |
|---|---:|---|
| sherpa-onnx-c-api.dll | 5864960 | `ed3560d8abd22766f97c873c00e51701fa92be2a2b9a20646e21a8cde681fb6a` |
| onnxruntime.dll | 17799168 | `7f66f939a881baf4f46a2216496798edf4a1429878b646d12674aa62f27d8a25` |

[Doctor and voice setup](../../src-tauri/src/speech_resources.rs)
check the native paths and lengths without loading a library. An old
Python installation cannot supply a missing file. The [live adapter](../../bridge/windows/speech_detect.py)
still runs in Python. The DLLs use the same C ABI. The remaining live
session, agent and runtime checks still need the interpreter.

## Measurement

The [runner](../bench_speech.py) exercised the previous staged build
at `426e460b` and the new release build. `--layout wheel` denotes the
former library location. Both versions already used Rust for local
detection. Both use the same embedded interpreter, speech DLL and two
native libraries. The worker verifies its layout and performs one
pinned C API readiness check before sending the ready signal. This
includes the DLL check in startup, outside the detector timers.

One isolated process per version replays 299 synthetic 20 ms blocks
through each of two detectors. The first pass is separate from the
30 warm passes. Timers include construction, feed, state queries and
teardown. The controller checks flags, onset and silence boundaries,
preroll and fingerprints. Warm p95 is nearest rank. CPU and wall time
in the warm section cover all 30 passes. Memory and I/O are bytes.
Counters include the worker and its console. Peak sums add process
peaks. A single launch is sensitive to machine state. This is not a
measurement of live inference, model loading or end-to-end voice latency.

| Metric | [Before](speech-layout-before.json) | [After](speech-layout-after.json) |
|---|---:|---:|
| Start worker ms | 13.8077 | 42.0617 |
| Ready with DLLs checked ms | 905.3491 | 2848.7712 |
| Launch through first trial ms | 908.3837 | 2851.8353 |
| Close ms | 51.4118 | 42.7655 |
| cold floor ms | 0.93610 | 1.01260 |
| cold energy ms | 0.73720 | 0.74620 |
| cold wall ms | 2.1897 | 2.2883 |
| cold cpu ms | 156.25 | 406.25 |
| cold private | 20320256 | 20393984 |
| cold ws | 36286464 | 36360192 |
| cold peak commit sum | 21524480 | 21860352 |
| cold peak ws sum | 37879808 | 38035456 |
| cold read bytes | 26631778 | 26632417 |
| cold write bytes | 268 | 269 |
| cold threads | 7 | 7 |
| cold handles | 249 | 249 |
| cold processes | 2 | 2 |
| warm floor median ms | 0.70445 | 0.72425 |
| warm floor p95 ms | 1.18810 | 1.12780 |
| warm energy median ms | 0.67870 | 0.69440 |
| warm energy p95 ms | 0.93210 | 0.91390 |
| warm wall ms | 508.5816 | 531.8027 |
| warm cpu ms | 31.25 | 46.875 |
| warm private | 20320256 | 20393984 |
| warm ws | 36290560 | 36364288 |
| warm peak commit sum | 21524480 | 21860352 |
| warm peak ws sum | 37879808 | 38035456 |
| warm read bytes | 26631783 | 26632422 |
| warm write bytes | 929 | 929 |
| warm threads | 7 | 7 |
| warm handles | 249 | 249 |
| warm processes | 2 | 2 |
| Surviving children | 0 | 0 |

**Installation remains on hold.** The fingerprints for both detectors
match on all 31 passes. Each run used one embedded interpreter and a
console and left no children. The warm medians increased by 19.8 µs
for floor and 15.7 µs for energy. Both p95 times and close time fell.
The first trial including launch took 2.852 s compared with 0.908 s.
Cold CPU grew by 250 ms. Warm CPU grew by 15.625 ms at the available
counter resolution. Both private memory snapshots increased by 73,728
bytes. Launch variability and the single trial per build leave the
cause unresolved. No antivirus setting was changed.

## Package size

The [file comparison](speech-layout-size.json) starts at the installed
`07b38d43`. Against the [previous development package](play-size.json),
the uncompressed inputs increased from 505,075,409 to 505,125,050
bytes. The 23,664,128 bytes in the two libraries moved out of the
runtime. They appear exactly once in the new total. The 98 Vayun
Python files total 1,607,628 bytes, a decrease of 23 bytes from the
shorter adapter path. The desktop program grew by 49,664 bytes to
14,176,768 bytes. These figures include all changes between builds,
including the new local checked plans and waits.

| Staged file | SHA-256 |
|---|---|
| Desktop | `5E94FD19F447732C9F071950E89B6D53A273C1B7C0AD10DB662F2950136EA9C0` |
| Rust speech DLL | `E8DE411F1DD8BE515318585A34C65F4518C544BF1E9CC28E9DECEAE6EDF1A3A3` |

## Reproduction and limits

[Job counters](speech-layout-jobs.csv) cover the Windows test runner
at 10% CPU, 1,920 MiB committed memory for the whole job, 32 processes,
one Cargo worker, one Rust test thread and no overlapping suites.
Each command was run with separate memory checks and launch spacing.

- `qa/bench_speech.py --layout wheel --out build/speech-layout/before.json`
  and `--layout detached --out build/speech-layout/after.json` ran
  under isolated CPython with bytecode writes disabled. No user profile,
  speech model, microphone, real desktop input or provider was used.
- `unittest.main` ran the scripts tests for Windows speech preparation,
  runtime bundling, package comparison, probe benchmarking, driver
  staging and Windows limits. All 82 passed. PowerShell parsed the
  three modified build scripts without errors.
- Rustfmt covered the changed modules. Under `src-tauri/Cargo.toml`,
  `cargo test --locked --lib --no-fail-fast -- --test-threads=1` passed
  880 and ignored 24. `cargo clippy --locked --tests -- -D warnings`
  passed.
- `scripts/build-windows-app.ps1 -WithRuntime -NativeDrive` used the
  existing private runtime. The staged application includes the checked
  plan and wait changes too. It is separate from the installed copy.
- The isolated staged interpreter ran `-I -B -S qa/check_native_speech.py`
  and the packaged interpreter ran `-B -s scripts/check_runtime.py`
  with the staged bridge on its import path and the screen stream
  check enabled. `qa/compare_windows_runtime.py` measured installed
  and staged package inputs without starting either desktop program.

The targeted Windows checks above replaced the POSIX `scripts/test.sh`.
The unrelated bridge tests, overlay unit tests, additional executable
integration and stress runs, non-Windows builds, real devices, live
models, clean VM, fresh wheel download and actual NSIS install or
upgrade were outside this check. Existing privacy and installation
gates still apply.
