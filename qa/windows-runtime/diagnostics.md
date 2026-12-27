# Windows diagnostic work on 27 December 2026

The installed application remains `07b38d43`. The comparison uses the
interpreter and bridge staged from `22fbd566`. The new Windows package
keeps the import and local capability checks in `runtime_probe.py`. The
provider check and the optional ping run in Rust. The source checkout
retains its original doctor interface.

## Measurement scope

[bench_runtime_probe.py](../bench_runtime_probe.py) runs one isolated
interpreter per variant, once for a cold result and five times with the same
interpreter and imports for the warm median. Cold starts include harness
startup through receipt of the first validated result. Warm times measure
module lookup and the Python entry point. Shutdown starts at the request
to quit. Process samples include a console host where present. CPU is
cumulative for launch through first result and a delta across five warm
requests. Peak commit sums the observed process peaks. It can differ from
the peak of the entire [test job](orchid-jobs.csv).

These are per-component samples. The desktop creates a fresh process when
it needs Python. It does not reuse these warm imports. The measurement
omits the Rust host, catalogue comparison, optional ping, UI and installer.
The original entry point checks a synthetic Ollama selection. The candidate
only checks the dependencies and the status of the local tools. The status
variant intentionally skips agent imports. Local inference is disabled
throughout. No actual endpoint, key, personal window, audio or input is used.
All successful workers returned the expected answer with no remaining
child processes. There is one cold sample per variant, no cache flush and
no basis for claiming statistical equivalence.

The outer Windows job ran one suite at a time with a hard CPU limit of 10%,
1,920 MiB of aggregate committed memory and 32 processes at below-normal
priority. Use CPython 3.12.16 directly for the harness within that job.
Launch the following variants separately, allowing at least 30 seconds
after a worker exits before starting the next.

```powershell
& $driver -I -B qa/bench_runtime_probe.py --reference --out build/orchid-direct-reference.json
& $driver -I -B qa/bench_runtime_probe.py --full --out build/orchid-direct-full.json
& $driver -I -B qa/bench_runtime_probe.py --status --out build/orchid-direct-status.json
```

The old stage must still have its original `doctor.py`. The candidate
uses a temporary copy of the Python manifest entries and the shared
`providers.json`. The first staging attempt omitted that catalogue and
failed. The corrected harness tests its inclusion.

## Initial comparison

The first successful set used the virtual environment launcher. The log
showed a second CPU and memory limiter inside the outer job. In that
configuration the [old helper](orchid-reference.json) took 79.085 s,
the [full candidate](orchid-full.json) 89.070 s and the
[status helper](orchid-status.json) 4.837 s to return the first result.
The full candidate also needed 10.699 s to close. This could exceed the
desktop's 90 s limit under nested throttling. Keep these samples separate.

Running the same three variants with the base interpreter as harness kept
the existing job limits and avoided the extra limiter. The worker remained
the exact same staged executable. This first candidate still had 104 Python
files, including three platform modules removed later.

| Metric | [Previous](orchid-direct-reference.json) | [Full](orchid-direct-full.json) | [Status only](orchid-direct-status.json) |
| --- | ---: | ---: | ---: |
| Launch to first answer, ms | 14207.002 | 10749.984 | 475.903 |
| Warm median, ms | 40.013 | 47.806 | 0.235 |
| Close, ms | 1386.590 | 1751.161 | 31.763 |
| Cold CPU, ms | 11046.875 | 9984.375 | 453.125 |
| CPU over five warm checks, ms | 203.125 | 218.750 | 0 |
| Peak commit sum, bytes | 279883776 | 278827008 | 31047680 |
| Peak working set sum, bytes | 308830208 | 308670464 | 47325184 |
| Final handles | 500 | 501 | 262 |

Zero means the CPU counter did not advance at its 15.625 ms resolution.
The initial full candidate improved the first result but took longer for
warm checks and shutdown. This does not clear the release gate.

## Windows manifest after pruning

The new manifest replaces `doctor.py` and also drops TextEdit save handling,
Linux shell checks and RapidOCR. Those imports now happen on the paths that
need them. Windows still reads the driver's OCR and checks the text at a
point. The shell's cover prefix and the conditions on which a click stops
are unchanged. Import discovery skips enumerating submodules of plain
modules while retaining all package walks, symbol checks and the driver's
availability test.

| Python source selection | Files | Bytes |
| --- | ---: | ---: |
| Installed `07b38d43` | 108 | 1716453 |
| Previous stage `22fbd566` | 104 | 1677460 |
| Current manifest, local source bytes | 101 | 1654974 |

These are Windows working-tree byte counts, including line endings. They
exclude the interpreter, third-party packages and all other assets. No
installer-size conclusion follows from these counts.

| Metric | [Previous](orchid-direct-reference.json) | [Full, 101 modules](orchid-direct-final-full.json) |
| --- | ---: | ---: |
| Launch to first answer, ms | 14207.002 | 10007.789 |
| Warm median, ms | 40.013 | 39.503 |
| Close, ms | 1386.590 | 1347.701 |
| Cold CPU, ms | 11046.875 | 9140.625 |
| CPU over five warm checks, ms | 203.125 | 187.500 |
| Peak commit sum, bytes | 279883776 | 278351872 |
| Peak working set sum, bytes | 308830208 | 308015104 |
| Final bytes read | 64881258 | 64845882 |
| Final bytes written | 338 | 337 |
| Handles after first and last checks | 500 and 500 | 501 and 501 |
| Final threads | 11 | 11 |

The new helper had one more handle. Neither count grew between the two
snapshots. No surviving process was observed. A five-call sample cannot
rule out a leak. The overall Windows gate stays open. To repeat the final
checks, use the commands above with fresh paths ending in
`orchid-direct-final-full.json` and `orchid-direct-final-status.json`.

### Status-only path

The [101-module candidate](orchid-direct-101-status.json) originally loaded
the click loop and text checks when the local backend was disabled.
[Deferring both imports](orchid-direct-final-status.json) reduced first
answer time from 687.301 to 194.252 ms. Warm median went from 0.168 to
0.158 ms. Cold CPU went from 515.625 to 187.500 ms and peak commit sum
from 30,584,832 to 19,124,224 bytes. Five warm checks included one
additional 15.625 ms CPU counter tick. These numbers measure Settings
fallback discovery with the backend disabled. Normal stock Windows x64
Settings already has a Rust fast path.

## Checks and limits

The offline suites used `python -B -m pytest -q -m "not live"` with one
process, split after the system memory guard stopped a combined run.
Session and platform tests passed 221 cases. OCR and watch tests passed
251. Provider, bundle, Linux area, mocked model and benchmark tests passed
143 with 55 subtests. The tested files are below.

```text
bridge/tests/test_platform_imports.py
bridge/tests/test_textedit_save.py
bridge/tests/test_session.py
bridge/tests/test_shell_ui.py
bridge/tests/test_area_stream.py
bridge/tests/test_local_status.py
bridge/tests/test_point_check.py
bridge/tests/test_watch_click.py
bridge/tests/test_screen_text.py
bridge/tests/test_watch_area_linux.py
bridge/tests/test_jiuwen_agent.py::test_the_area_mode_is_possible_only_with_a_local_model_off_the_cpu_with_text_recognition
bridge/tests/test_jiuwen_locate.py
bridge/tests/test_runtime_probe.py
bridge/tests/test_doctor.py
scripts/tests/test_bundle_runtime_windows.py
scripts/tests/test_compare_windows_runtime.py
scripts/tests/test_runtime_probe_bench.py
```

The three subprocess cases in `test_doctor.py` and
`test_rapidocr_reads_a_drawn_word` were excluded to avoid repeated launches
and optional real OCR inference. Dependency deprecation warnings were
present. The bundle comparison first failed to recognize older layouts.
The revised tests cover the 108, 106 and 104 module baselines and reject
mixed or stale files. The import allowlist test initially rejected a nested
Linux guard. It now checks both enclosing conditions.

With limited commit headroom, an isolated `rustc --test` harness used the
current doctor sources, the production validation functions and existing
Cargo dependencies. The first link lacked the Windows import library.
After adding its cached library path the Windows path assertion failed.
Correcting the expected path separators and matching the explicit telemetry
disable value gave 24 passed, two manual measurements ignored. This run
covers only the diagnostic module. The Windows guard also stopped a full
Cargo command at a job peak of 1412.9 MiB on system-wide pressure. Neither
stop is a pass or evidence of exceeding the job's own memory limit.

A second build reached a peak of 1735.4 MiB and stopped for the same
reason. It produced the three Windows integration executables first.
Running the resulting executables with `--test-threads=1`, spaced by at
least 32 seconds, passed 27 doctor, 15 voice setup and 22 update cases.
A guard stop during the gap after voice setup explains the separate
update job. The full library test target did not finish building.
`cargo clippy --locked --manifest-path src-tauri/Cargo.toml -- -D warnings`
passed for the production Rust changes. The focused harness included
the subsequent regression tests.

```text
cargo test --locked --manifest-path src-tauri/Cargo.toml --lib --test update --test doctor --test voice_setup --no-fail-fast -- --test-threads=1
```

No new installer was built. The full Cargo run, general Windows test
matrix, repeated CLI discovery launches, unchanged WebView tests, live
models, microphone, actual input, cross-platform smoke checks and clean VM
remain outside this evidence. The resource guard, pacing requirement and
offline test scope limit these checks. Cloud Handoff remains experimental.
Phase 1 stays open and the original C# helpers remain in the application.

## Offline command-line verification

The second Cargo attempt built the debug desktop before the remaining test
target exceeded system headroom. Its SHA-256 was
`5073ACFFD11B2E617315E61BEE98F156425BB2B2608BCE7EF4A4EBA2D42CE477`.
The checks used separate disposable profiles, 101 modules from the Windows
manifest, the provider catalogue and a temporary directory junction to
the prior runtime. No user settings were copied. Both the development home
and the bridge path were explicitly set. The task model was the keyless
`ollama/offline-check` fixture and `VAYUN_LOCATE=off`. Neither command
included `--ping`.

With `VAYUN_NATIVE_DOCTOR=1`, [the file check](orchid-meta.json) returned
zero, reported the selected model and its key requirements, and warned that
imports had not been tested. It also identified the disabled local tools.
The clock covered startup through process exit, including Tauri's debug
initialization. This is a functional smoke test, separate from the
worker timings.

The debug CLI's default import check initially hit the system pressure
guard at 554.9 MiB for its job. It did not reach a verified result. The
harness had already set `OPENBLAS_NUM_THREADS=1` and `OMP_NUM_THREADS=1`.
The Rust command now also sets these on the diagnostic child only. Actual
agent execution and user environment variables are unchanged. This aligns
the worker configurations. The available numbers cannot attribute the
stop to a library or establish a specific saving from the new limits.

The added `doctor::native::tests::offline_packaged_imports` check requires
a temporary Windows bridge containing only the manifest modules and
provider list, with the packaged runtime in `runtime/`. Give it an
isolated profile and environment, set `VAYUN_LOCATE=off` and point
`VAYUN_TEST_BRIDGE` to that directory. It has no key or endpoint input
and no ping. Run it once under the outer job, separately from the normal
suite.

```text
cargo test --locked --manifest-path src-tauri/Cargo.toml --lib doctor::native::tests::offline_packaged_imports -- --exact --ignored --nocapture --test-threads=1
```

The temporary junction was removed after each attempt. The isolated Rust
host was recompiled after the two thread settings changed. All 24 regular
diagnostic tests passed again. Three opt-in tests were ignored in that
run, including the staged import test above. A new desktop binary has
not yet been built with the thread limits.

Once system commit fell, the explicit isolated import test passed against
all 101 staged manifest modules and the existing packaged interpreter.
The isolated Rust test host ran the real import probe. Its four checks
finished in 10,379 ms, with 10,427 ms elapsed for the process and a
314.0 MiB peak for the [outer job](orchid-jobs.csv). The test used no
model or ping and left stderr empty. This result covers the diagnostic
module. It does not verify a full desktop CLI launch or quantify the
effect of the thread limits on total desktop memory.
