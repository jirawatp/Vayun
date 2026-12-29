# Spoken commands and number confirmation on Windows

The packaged [Rust policy](../../native/speech/src/policy.rs) now evaluates
spoken intent, evidence, pause state and echo. The same library compares
[amounts and identifiers](../../native/speech/src/numbers.rs), handles
[unfinished numbers](../../native/speech/src/uppercase.rs) and builds
readbacks. The existing session retains authority over the question,
ownership checks, pause and input. The Python session and its Unicode
normalization and OpenCC converter still ship. Removing the Windows
runtime remains a Phase 1 requirement.

## What changed

* A mixed reply such as “yes ไม่” used to lose its Thai refusal during
  English extraction. The first check on both `main` and the preview
  branch reproduced the false confirmation. Eight of the 18 focused cases
  failed on the old function. Both implementations now reject an
  unrecognized non-ASCII word or a question marked with `?`, `¿` or `؟`.
* When building a readback failed, both versions of the old session
  retained an unanswered request. The focused session test reproduced
  the exception. The corrected session creates one prompt, pauses a
  running task and shows the prompt before associating an answer.
  A conversion failure clears pending confirmation and prompts for
  a new request. A later yes cannot apply the lost instruction.
* An added case for overlapping Chinese field labels failed on the
  first DLL. The final parser consumes labels in order and preserves
  leading zeros in account identifiers. Adjacent values must match at
  complete token boundaries. Neither partial numbers nor a word from
  a longer negative sentence can confirm a readback.
* The adapter passes normalized UTF-8, keeps command and answer tags
  exact and limits a request to 64 KiB and 512 fields. The bounded
  echo comparison uses one row and at most two million edit cells.
  Invalid input and conversion errors cannot grant a voice approval.
  Matching failure, audio quality and echo are separate checks. These
  changes add no remote endpoint or permission.

## Measurement

The offline harness (`qa/bench_voice_policy.py`) uses the
speech process monitor (`qa/bench_speech.py`). Before changing the
Windows resources, it measured the staged interpreter and original
Python policy from `29b5d892`. The second run uses the same interpreter
and the new Windows release's adapters and DLL. The two stricter
confirmation rules are covered by separate tests. Both timed versions
must produce the same fixed answers for the 38 shared cases.

Each column uses one fresh isolated process, then the same process for
30 warm trials. Each trial times four groups in order. Intent covers
12 decisions, echo five comparisons, numbers 12 conversions and
checks, and hold nine pause and word-count checks. Each row in
milliseconds covers the whole indicated group. First use includes
library loading when triggered by a case. The parent validates the
trace fingerprint, samples working set and private bytes, CPU, I/O,
threads and handles including any console child, then checks for
survivors on exit. Warm p95 uses nearest rank. CPU counters can be
coarse. Windows caches and security settings were left intact.
This measures synthetic voice policy, with no microphone, desktop
input, transcription model or provider calls. One launch per column
cannot establish a startup distribution or rule out a leak.

| Metric | [Before](words-before.json) | [After](words-after.json) |
|---|---:|---:|
| process create ms | 27.1868 | 52.8149 |
| ready ms | 1264.1669 | 2362.2251 |
| launch through first trial ms | 1814.2029 | 2404.9713 |
| close ms | 48.0523 | 48.6999 |
| intent first ms | 544.41400 | 42.04530 |
| intent warm median ms | 0.18330 | 0.15410 |
| intent warm p95 ms | 0.37390 | 0.24200 |
| echo first ms | 2.58670 | 0.16850 |
| echo warm median ms | 1.61450 | 0.17325 |
| echo warm p95 ms | 2.21700 | 0.24860 |
| numbers first ms | 2.50540 | 0.14550 |
| numbers warm median ms | 0.12300 | 0.06465 |
| numbers warm p95 ms | 0.21790 | 0.12600 |
| hold first ms | 0.05050 | 0.02660 |
| hold warm median ms | 0.03755 | 0.02320 |
| hold warm p95 ms | 0.05980 | 0.04210 |
| cold wall ms | 549.9382 | 42.6558 |
| cold cpu ms | 234.375 | 328.125 |
| cold private | 23748608 | 23576576 |
| cold ws | 40075264 | 40759296 |
| cold peak commit sum | 23748608 | 23576576 |
| cold peak ws sum | 40075264 | 40759296 |
| cold read bytes | 3057974 | 3069268 |
| cold write bytes | 456 | 453 |
| cold processes | 2 | 2 |
| cold threads | 7 | 7 |
| cold handles | 223 | 249 |
| warm wall ms | 585.0421 | 493.8543 |
| warm cpu ms | 78.125 | 15.625 |
| warm private | 23748608 | 23576576 |
| warm ws | 40079360 | 40759296 |
| warm peak commit sum | 23748608 | 23576576 |
| warm peak ws sum | 40079360 | 40759296 |
| warm read bytes | 3057979 | 3069273 |
| warm write bytes | 1701 | 1651 |
| warm processes | 2 | 2 |
| warm threads | 7 | 7 |
| warm handles | 223 | 249 |
| leftover processes | 0 | 0 |

**The release gate is still open.** The median warm times fell for all
four groups. Intent was 15.9% faster, echo comparison 89.3%, number
handling 47.4% and the short pause and syllable checks 38.2%. The
CPU counter advanced by 15.625 ms over the 30 warm runs, down from
78.125 ms. Warm private bytes fell by 172,032. Neither process tree
survived shutdown.

The first trial itself completed sooner after the ready signal. However,
the new worker reached ready 1,098.06 ms later. Launch through the first
completed trial rose by 590.77 ms. Cold CPU rose by 93.75 ms, total
process CPU by 31.25 ms and close time by 0.65 ms. The warm working set
grew by 679,936 bytes, reads rose by 11,294 bytes and the active process
tree retained 26 extra handles. The measured host includes the Python
interpreter. This trial cannot isolate OS scheduling, scanning or library
loading as causes of the difference. It does not time Vayun desktop
startup or end-to-end MCP latency.

## Uncompressed Windows package

[The file comparison](words-size.json) uses the installed version `07b38d43`
as its baseline. Relative to the [previous development package](speak-size.json),
the stage grew by 69,671 bytes to 505,064,421 bytes. The DLL grew by
89,600 bytes and the app by 512. The 99 first-party Python modules fell
from 1,627,344 to 1,606,903 bytes. This includes the packaged line
endings. The two policy modules alone shrank by 18,687 bytes. Both
names remain as adapters. There is still a full embedded interpreter.
No installer or user configuration changed.

| Release file | Bytes | SHA-256 |
|---|---:|---|
| `vayun.exe` | 14,127,104 | `04197ef3de01c7d44ce3224cb41a0224188b5aac7d783df051530925e53351ad` |
| `vayun_speech.dll` | 314,368 | `8f0e8d58f02275987f83ff016882b2124ef3f02f7b6636cd1b76576e67398c01` |

## Reproduction and scope

Use the [Windows test guard](../../scripts/test_windows.py) with the
[recorded CPU, memory and pacing settings](words-jobs.csv). One build
worker and one Rust test thread. No AV or system policy changes. Paths
below are relative to the project. Use a new filename for each report.

1. `python -I -B qa/bench_voice_policy.py reference --out build/voice-policy/before.json`
   ran while the previous package was staged. Its desktop hash and
   both Python files were compared with the expected inputs first.
2. The initial language test ran the isolated `is_yes` implementation
   from local `main` and checked the Thai case on the preview branch.
   For the missing readback, an isolated method with a failing
   converter reproduced the issue on each branch. The old preview
   session failed the new `test_failed_readback` case.
3. `scripts/generate_speech_words.py --check` verified the Unicode 15
   alphanumeric, decimal and digit ranges against the packaged CPython.
   Using development Python, `pytest -q -m "not live"` on
   `test_voice_confirm_language.py`, `test_live_voice_numbers.py` and
   `test_voice_numbers.py` passed 133 tests in the reference checkout.
4. For `native/speech/Cargo.toml` use the release path remapping flags
   and `CARGO_TARGET_DIR=build/speech`. Set `VAYUN_TEST_SPEECH_DLL` to
   the existing absolute Sherpa C API DLL path. Format with `cargo fmt`.
   `cargo test --locked --lib -- --test-threads=1 --include-ignored --skip sherpa::tests::pinned_models_can_process_synthetic_silence_and_restart`
   passed 34 and filtered out one real-model trial. Both
   `cargo clippy --locked --tests -- -D warnings` and
   `cargo build --locked --release` passed. The first overlap case
   failed on the initial DLL and passed after the fix.
5. `python -I -B -S qa/check_voice_policy.py --fixture` used a copy
   of the release DLL with the three required adapters in
   `build/voice-policy/candidate`. Each input must match its source
   byte for byte. The independent Python comparison uses the reviewed
   checkout including the stricter confirmation rule. The state test
   combines 26 hearings, all 512 Boolean states and three possible
   starting pause states. Echo, display, number and evidence checks
   include deterministic mixed strings. Input limits and converter
   errors have separate negative tests.
6. The packaging tests used `unittest` with `scripts.tests` modules
   `test_prepare_windows_speech`, `test_bundle_runtime_windows`,
   `test_compare_windows_runtime`, `test_runtime_probe_bench`,
   `test_prepare_windows_driver` and `test_windows_limits`. All 69 passed.
7. For `src-tauri/Cargo.toml`,
   `cargo test --locked --lib --no-fail-fast -- --test-threads=1` passed
   856 and ignored 23. `cargo clippy --locked --tests -- -D warnings`
   passed. The two edited Rust core files were formatted separately.
8. `scripts/build-windows-app.ps1 -WithRuntime -NativeDrive` compiled
   TypeScript, Vite and the Rust release from the existing pinned inputs.
   The staged driver and speech libraries, all 99 Python module hashes
   and the Windows path check passed. No installer was run.
9. `python -I -B qa/bench_voice_policy.py rust --out build/voice-policy/after.json`
   produced the second column. With the staged interpreter,
   `python -I -B -S qa/check_voice_policy.py` validated all three
   module copies and the exact release DLL. It printed 39,936 matching
   state and hearing pairs and 19,980 matching text and number checks.
   Broken conversion, oversized and malformed input, excessive echo
   work, unrecognized length and overlapping account and amount labels
   all passed the negative checks.
10. The packaged interpreter passed `scripts/check_runtime.py` with the
    Windows stream check. It verified the policy and local speech ABI,
    resolved the standalone driver and ran the screen stream helper's
    display listing. No screen image or user input was collected.
11. `python -I -B qa/check_voice_sessions.py` with development Python
    ran 29 modules against the staged package. All 1,026 tests passed in
    33.51 seconds. The selection includes `test_live_voice*.py`,
    `test_voice_*.py` except the checkout-only `test_voice_models.py`,
    and `test_local_words.py`. The initial audit hook blocked the Windows
    asyncio wake-up socket, so the failing test process was stopped.
    After permitting socket pairs, 1,024 passed and two fake WebSocket
    provider tests failed during local bind. The final guard permits
    connections only to ephemeral loopback listeners held by this
    process. No network model or real account was used.
12. `qa/compare_windows_runtime.py` compared the installed baseline with
    the unpacked release. Peak committed memory across all guarded jobs
    was 1,608.2 MiB. The job cap was 10% CPU, 1,920 MiB committed memory
    and 32 processes. Jobs ran serially with pauses between launches.

### Checks outside this run

The supervised Windows checks above replace the POSIX `scripts/test.sh`
wrapper for this change. No fresh interpreter build, dependency download,
installer, clean VM, Linux display test, desktop input, microphone,
provider request or model inference was run. Local model weights were
unavailable. Ignored tests include separate benchmarks, device and OCR
trials. The executable integration suites `mcp_mode`, `update`, `doctor`
and `voice_setup` were left out to avoid bursts of process launches and
device dependencies. Vitest, the complete bridge suite and unrelated
script checks were outside the changed paths. The UI was compiled. This
run gives no long-term retention, GPU or complete desktop and MCP
release measurement. No installation or Cloud Handoff change.
