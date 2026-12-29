# Windows local speech

27 December 2026. [Detection](../../native/speech/src/detector.rs) and
[streaming recognition](../../native/speech/src/sherpa.rs) now run in
Rust in the packaged app. The two Windows adapters still run in the
Python voice session. The native worker loads the pinned Sherpa C
library and ONNX Runtime. No Python Sherpa binding is needed at runtime.
This change is confined to Windows packaging. A checkout can still
exercise the original Python implementation.

## Scope of the comparison

The runner (`qa/bench_speech.py`) starts one isolated host per column
under the Windows job limit. The Python reference uses the unmodified
detectors from `3238487f`. The other four hosts use the same staged
interpreter with the Windows detector adapter and Rust release DLL.
One trial runs both detectors on 299 synthetic 20 ms PCM16 blocks each.
A knock, a pause inside a phrase, steady noise and a quiet syllable
exercise the onset threshold, continuation deadline, noise adaptation
and quiet tail. Each of the 31 trials per column checks every event,
its timestamp, exact preroll bytes and four state fields per block
against the same independent expected trace. The fingerprints match
in all five files. Neither detector needs weights or uses a microphone.

The first trial follows the ready marker. The Floor timer includes
initial DLL loading on first use. Energy runs second on the same host.
Warm results cover 30 trials without another process launch. Each
trial creates and releases fresh detectors. p95 is nearest rank. Byte
counts, handles, threads and CPU cover the process tree including the
console helper. CPU time is measured in increments and wall times can
include scheduler delays, security scans and the hard CPU limit. No
system cache or security setting changed.

The reviewed build bounds memory views by byte length and clears
the PCM16 scratch buffer after transcription. The benchmark does not
exercise the recognizer. The final two runs use the same adapter, which
defers loading the DLL for the idle placeholder until its first audio input. Model-backed listeners
still load during readiness checks. Each run includes real detector
input, so it is not a measurement of the idle session. Differences
between single launches cannot be attributed to one change or used
to predict full desktop startup or actual voice response time.

| Metric | [Python](speak-before.json) | [Rust initial](speak-first.json) | [Rust reviewed](speak-reviewed.json) | [Rust lazy](speak-lazy.json) | [Rust packaged](speak-after.json) |
|---|---:|---:|---:|---:|---:|
| process create ms | 17.38 | 7.6493 | 8.5966 | 12.3857 | 10.2456 |
| ready ms | 857.4834 | 710.6201 | 727.4628 | 930.0928 | 1188.9488 |
| launch through first trial ms | 871.8862 | 1302.9428 | 1310.9871 | 950.0761 | 1206.8619 |
| close ms | 47.3618 | 59.6503 | 51.6628 | 43.9729 | 53.496 |
| floor first ms | 7.42630 | 589.58040 | 581.37100 | 17.62940 | 15.73710 |
| floor warm median ms | 6.50165 | 1.35600 | 0.70875 | 0.74665 | 0.72805 |
| floor warm p95 ms | 528.13670 | 1.53540 | 0.97900 | 1.33030 | 1.32790 |
| energy first ms | 5.53460 | 1.23340 | 0.78450 | 0.75040 | 0.92460 |
| energy warm median ms | 6.17985 | 1.32900 | 0.68445 | 0.70420 | 0.69835 |
| energy warm p95 ms | 528.47720 | 1.45380 | 0.91390 | 1.29720 | 1.41400 |
| cold wall ms | 13.6213 | 591.7389 | 582.8407 | 19.0158 | 17.294 |
| cold cpu ms | 171.875 | 156.25 | 187.5 | 171.875 | 109.375 |
| cold private | 20422656 | 20361216 | 20627456 | 20656128 | 20324352 |
| cold ws | 34983936 | 36376576 | 36626432 | 36143104 | 36376576 |
| cold peak commit sum | 20422656 | 20361216 | 20627456 | 20656128 | 20324352 |
| cold peak ws sum | 35139584 | 36376576 | 36626432 | 36143104 | 36376576 |
| cold read bytes | 2950232 | 2960353 | 2934628 | 2904655 | 2904655 |
| cold write bytes | 270 | 272 | 271 | 270 | 270 |
| cold processes | 2 | 2 | 2 | 2 | 2 |
| cold threads | 7 | 7 | 7 | 7 | 7 |
| cold handles | 223 | 249 | 249 | 249 | 249 |
| warm wall ms | 3527.9396 | 559.0406 | 45.2419 | 558.0751 | 559.3661 |
| warm cpu ms | 406.25 | 62.5 | 46.875 | 46.875 | 31.25 |
| warm private | 20422656 | 20361216 | 20627456 | 20656128 | 20324352 |
| warm ws | 34992128 | 36376576 | 36626432 | 36143104 | 36376576 |
| warm peak commit sum | 20422656 | 20361216 | 20627456 | 20656128 | 20324352 |
| warm peak ws sum | 35139584 | 36376576 | 36626432 | 36143104 | 36376576 |
| warm read bytes | 2950237 | 2960358 | 2934633 | 2904660 | 2904660 |
| warm write bytes | 998 | 986 | 926 | 945 | 933 |
| warm processes | 2 | 2 | 2 | 2 | 2 |
| warm threads | 7 | 7 | 7 | 7 | 7 |
| warm handles | 223 | 249 | 249 | 249 | 249 |
| leftover processes | 0 | 0 | 0 | 0 | 0 |

**Performance gate remains open.** With the exact packaged library,
warm median fell by about 89% for both detectors. Warm CPU fell from
406.25 to 31.25 ms over 30 trials and cold CPU fell from 171.875 to
109.375 ms. Private bytes fell by 98,304. However, the warm working
set grew by 1,384,448 bytes and the host used 26 more handles. Launch
through first trial was 334.98 ms slower than Python. Time to ready
accounts for 331.47 ms of this difference. Shutdown took 6.13 ms
longer. The preceding sample with the same adapter took 950.08 ms
through first trial. The difference between launches illustrates the
uncertainty of a single cold sample. No process survived shutdown.
Matching private bytes before and after this short loop cannot rule
out a long-term leak. Real speech, command recognition and Silero
inference remain unmeasured.

## Native libraries and checks

The versioned [2.0.4 C header](https://github.com/k2-fsa/sherpa-onnx/blob/v2.0.4/sherpa-onnx/c-api/c-api.h)
matched the header in the [Windows wheel](https://pypi.org/project/sherpa-onnx-core/2.0.4/)
after newline normalization. The checked wheel SHA-256 was
`c4ae7a06bedc35b52f1278c2dbddd5d33758ae0573a11357bcf87577c8502574`.
No external binary from this comparison was run. The existing Windows
build libraries supplied the two DLLs. The loader verifies each digest,
the loaded file path, version and the required exports. Both Windows
adapter modules keep their original import names and load the new
`vayun_speech.dll` from beside the module.

## Package footprint

The [file comparison](speak-size.json) uses the previously installed
application as its baseline. Against the [prior stage](dry-size.json),
the uncompressed package fell by 8,060,563 bytes to 504,994,750 bytes.
It is 8,449,819 bytes smaller than the installed reference. The Windows
build still includes 99 first-party Python modules. Two now contain
session adapters. Their combined reduction was 8,175 bytes. The new
DLL adds 224,768 bytes. The desktop executable grew by 4,608 bytes.
The runtime shed 8,281,764 bytes from nine Sherpa sources, their nine
bytecode files, the extension and the unused C++ API library. The
license metadata and two native libraries remain. Upgrade cleanup uses
only those 20 relative names. Build backups reside outside the app.

| Measured artifact | SHA-256 |
|---|---|
| `vayun.exe` | `7c734988f33bb8125e529dd5946ae88f556697a18fb047c0561306067ff4b76f` |
| `vayun_speech.dll` | `952b493d10b2ebc9d95aa4292995e1f8b8633d4e1ef0b3057452086fae4f617c` |

## Reproduction

Use `scripts/test_windows.py` job controls. The [ledger](speak-jobs.csv)
records the complete process group limit of 10% CPU and 1,920 MiB of
committed memory. Peak job use was 1,648.6 MiB. One build worker, one test thread, separate executable
launches, memory checks and cooldowns were used. There was no system-wide
change, AV exception, installer, actual speech input or model download.

1. Run `python -I -B qa/bench_speech.py --reference --out build/speech/before.json`
   before staging. The test worker is the previous packaged interpreter.
2. For `native/speech/Cargo.toml`, use the Windows remapping flags with
   `CARGO_TARGET_DIR=build/speech` and locked `cargo test --lib`,
   `cargo clippy --tests -- -D warnings` and `cargo build --release`.
   Initially 15 tests passed and the real-model test was ignored. The
   first Clippy run flagged PCM chunk iteration and a divisibility check.
   Both were fixed before building the measured libraries.
3. Copy the DLL, a package initializer and the Windows detector adapter
   (as `_speech_native.py`) to an isolated `openskydive_bridge` directory.
   Repeat the benchmark with `--rust` followed by its absolute DLL path
   and a new output file per build. The first fixture also exercised
   `qa/check_native_speech.py --fixture` with the full bridge and pinned
   libraries. The final check runs against the staged app directly.
4. `cargo test --locked --manifest-path src-tauri/Cargo.toml --lib --no-fail-fast -- --test-threads=1`
   passed 856, ignored 23. Clippy with tests and warnings denied passed.
5. `scripts/build-windows-app.ps1 -WithRuntime -NativeDrive` reused the
   pinned runtime. It built TypeScript, Vite, the Rust libraries and the
   application. All 99 module hashes, driver resources, the vision DLL
   and the benchmarked speech DLL matched in the first build. `scripts/check_runtime.py`
   with the Windows stream check passed, including a helper display
   listing. `python -I -B -S qa/check_native_speech.py` verified ABI,
   PCM edge data and close behavior on the staged app. With missing
   local models the real live session refused activation. No actual
   provider or audio device was opened. `qa/compare_windows_runtime.py`
   produced the unpacked sizes.
6. `python -I -B -m unittest` with checkout and scripts paths added
   explicitly ran the modules in `scripts.tests` named
   `test_prepare_windows_speech`, `test_bundle_runtime_windows`,
   `test_compare_windows_runtime`, `test_runtime_probe_bench`,
   `test_prepare_windows_driver` and `test_windows_limits`. All 69 passed.
   Windows did not allow an unprivileged symlink in the initial test.
   The rerun used an NTFS directory junction to exercise the same
   rejection of redirected build inputs without changing permissions.
7. For the final speech library test, set `VAYUN_TEST_SPEECH_DLL` to
   the absolute path of the staged Sherpa C API library. Append
   `-- --test-threads=1 --include-ignored --skip sherpa::tests::pinned_models_can_process_synthetic_silence_and_restart`
   to the locked library test. Result was 16 passed and one real-model
   check filtered out. The synthetic recognizer additionally checks
   ownership and release counts across repeated turns. Clippy passed again.
8. A staged import of both adapters with `pytest -q -m "not live"`
   passed 222 checks in `bridge/tests/test_{local_words,voice_activity,voice_interrupt,voice_overlap,live_voice_numbers,live_voice_review}.py`.
   The test host used the isolated development environment, pytest-asyncio,
   empty model paths, one thread and the staged package first in the import
   path. Sherpa's Python binding was never imported.
9. Added a check for zero native loads at construction of a configured
   but inactive voice session. The original stage failed with
   `Inactive voice loaded a DLL`. Deferred loading for the two detectors
   without models until the first feed. Kept model checks on activation.
   Repeated the measured trial and release build. The staged check
   also covers closing before use, two-block onset and a custom quiet
   deadline. The release build and 99 module checks passed. A
   subsequent binary comparison failed in `speak-restage`. Cargo rebuilt
   the library after adding the test module and the new DLL hash
   differed from the previous measurement. A new sample uses the
   actual packaged DLL and adapter, checked byte for byte by SHA-256
   before measuring. The earlier samples are retained separately.
   With the new package `qa/check_native_speech.py` passed, including
   the check on session construction.
10. Repeated step 8 with the final Windows package and added
    `bridge/tests/test_live_voice.py` for fake-provider sessions,
    pause and interruption, voice prompts, privacy and cancellation.
    All 403 passed in 20.44 seconds, including the original 222.
    No real microphone or provider API was used.

## Unverified

The Windows checks above replace the POSIX `scripts/test.sh` wrapper
for this focused change. The full Python bridge and packaging suites,
Vitest and workflows outside the speech change were not repeated. The
UI was compiled, and Linux/Xvfb was outside this Windows run. The
`mcp_mode`, `update`, `doctor` and `voice_setup` executable suites and
ignored device tests were not run to avoid bursts of launches and
device access. There was no new network runtime build, installer run,
clean VM, model download, real microphone, provider call, GPU trial or
desktop action. Local weights were unavailable. Long idle retention,
real transcription, Silero timing, the desktop and MCP release gates
still need independent measurements. Keep the installed app unchanged.
