# Selecting saved app notes for local Windows requests

## Reference and candidate

[Ten synthetic requests](notes-cases.json) use the same five saved app
names on both sides. They include Thai text with ASCII separators, an
app name with a space, a punctuation suffix, an overlapping occurrence
and lookalikes inside larger words. Expected values contain app names
and all note texts for each selected app. The Python selector reads the
existing reference module. The Rust selector also validates command
fields, storage bounds, text, duplicate names and the serialized size
before it returns a subset.

Use one Windows job at a time, CPU 10%, aggregate job commit 1,920 MiB,
one Cargo job and one test thread. Leave at least 31 seconds between hosts.
The [resource ledger](fern-jobs.csv) records completed attempts. A test-only
closure needed an explicit borrowed parameter type in the first development
build. That attempt failed before testing.

The [raw results](notes-result.json) cover the first batch in each
process and 30 more batches. Each run checks the full resulting subset.
Median averages the two middle values. P95 uses rank 29 of 30.
Time excludes launch, imports, fixture parsing, checking results,
reading a settings file, obtaining consent and any model request.
The Rust worker repeats validation at admission. These timings are
for one selection pass. They cannot qualify an installed release.

| Time per 10 requests | Python reference | Rust release |
|---|---:|---:|
| First | 364.90 µs | 101.60 µs |
| Warm median | 76.30 µs | 30.20 µs |
| Warm p95 | 78.70 µs | 37.70 µs |

## Shared session measurements

The [same 93 Thai requests](local-changes.md) ran on the previous and
current Rust library test hosts, one launch apiece. This trace has no
saved notes and stops at the consent boundary. It checks overhead in the
shared path separately from selection. Act is the first turn of the
process. The first Dry and Guide turns reuse it. CPU and I/O samples are
cumulative. Private and peak commit figures are bytes. No leftover
process was observed. The current release test host SHA-256 is
`DCD67D12C3B4F6A2B06BB8BE54378CFF801A7C3F4985FFB7DFFF928B799F1AE6`.

| Thai session, release host | [Before](wind-release.json) | [After](fern-release.json) |
|---|---:|---:|
| process create ms | 11.967 | 8.845 |
| ready ms | 46.877 | 58.157 |
| launch through first trial ms | 49.543 | 60.048 |
| close ms | 34.371 | 28.485 |
| act prepare first, µs | 2223.700 | 1540.100 |
| act prepare warm median, µs | 15.300 | 22.950 |
| act prepare warm p95, µs | 65.300 | 44.500 |
| act stop first, µs | 5.600 | 4.600 |
| act stop warm median, µs | 2.000 | 3.100 |
| act stop warm p95, µs | 4.300 | 4.200 |
| act cpu ms | 31.250 | 31.250 |
| act private | 3768320 | 3731456 |
| act peak commit sum | 3792896 | 3768320 |
| act handles | 232 | 232 |
| act threads | 8 | 8 |
| act read bytes | 528 | 528 |
| act write bytes | 528 | 528 |
| dry prepare first, µs | 872.800 | 858.600 |
| dry prepare warm median, µs | 22.800 | 14.750 |
| dry prepare warm p95, µs | 80.300 | 34.200 |
| dry stop first, µs | 6.800 | 4.800 |
| dry stop warm median, µs | 2.100 | 2.000 |
| dry stop warm p95, µs | 4.200 | 3.400 |
| dry cpu ms | 31.250 | 31.250 |
| dry private | 3776512 | 3448832 |
| dry peak commit sum | 4116480 | 4091904 |
| dry handles | 232 | 232 |
| dry threads | 8 | 8 |
| dry read bytes | 546 | 546 |
| dry write bytes | 1012 | 1012 |
| guide prepare first, µs | 955.900 | 1043.400 |
| guide prepare warm median, µs | 14.600 | 22.950 |
| guide prepare warm p95, µs | 22.700 | 28.000 |
| guide stop first, µs | 6.300 | 5.900 |
| guide stop warm median, µs | 1.900 | 3.000 |
| guide stop warm p95, µs | 3.100 | 3.600 |
| guide cpu ms | 31.250 | 31.250 |
| guide private | 3620864 | 3481600 |
| guide peak commit sum | 4120576 | 4096000 |
| guide handles | 232 | 232 |
| guide threads | 8 | 8 |
| guide read bytes | 568 | 568 |
| guide write bytes | 1500 | 1501 |

Both hosts had the same sampled CPU time. Sampled private bytes and
peak commit fell in this comparison. The last peak commit sample
returned to the pre-steering value. Ready time, warm Act and Guide
medians and Guide p95 increased. The different launch results across
[three builds](local-changes.md) also show why single launches do not
establish a stable speed change. The installation criteria are still unmet.

## Verification

- `cargo test --locked --manifest-path src-tauri/Cargo.toml --lib --no-fail-fast -- --test-threads=1` passed 785 development tests, 17 ignored. This was before adding the shared fixture.
- `cargo clippy --locked --manifest-path src-tauri/Cargo.toml --tests -- -D warnings` passed.
- `python -I -B qa/bench_note_selection.py` completed the reference comparison.
- `cargo test --release --locked --manifest-path src-tauri/Cargo.toml --lib --config src-tauri/native-release.toml --no-fail-fast -- --test-threads=1` passed 785 tests in release with 18 ignored. The same optimization flags were used for the separate `native_agent::app_notes::comparison::note_selection_benchmark -- --ignored --exact --nocapture --test-threads=1` run. It passed.
- `qa/bench_local_follow_up.py --rust <release-host> --thai --out <report>` completed once.
- `node node_modules/vitest/vitest.mjs run tests/overlayState.test.ts tests/controller.test.ts tests/panelKeys.test.ts --pool=threads --maxWorkers=1` passed 324 tests in three files.
- In `bridge`, `python -B -m pytest -q -p no:cacheprovider tests/test_app_notes.py` passed 18 tests with one AnyIO warning about the deprecated pytest `CallSpec2` alias.

This Windows check used individual suites in place of `scripts/test.sh`.
It skips the full frontend, full Python bridge and build-script suites
because no UI implementation, Python runtime implementation or packaging
logic changed in this step. The process-heavy `mcp_mode`, `doctor` and
`update` integration tests, other ignored cases and installer runs were
deferred to keep binary launches spaced. No external service, real
desktop action, microphone or saved credentials were used. No live
model result or installed performance claim follows from this test.
