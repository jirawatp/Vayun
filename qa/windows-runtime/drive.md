# Windows setup and Demo Drive

The [job log](delta-jobs.csv) covers serial runs with a per-tree CPU hard
cap of 10% and 1,920 MiB committed memory. The Windows test guard uses
one Cargo job. Separate benchmark invocations of the same test executable
were spaced by more than 30 seconds. No user desktop, account, microphone,
input device, external model, downloaded speech asset or live endpoint
was needed.

## Matched host

Both sides used the same release library test host, SHA-256
`9fe86aab8ca087b9a28479bfe5bf86b88b2e77786c53bcb61271d8b0a298ba40`,
built like the [overlay measurements](README.md#matched-host-measurements).
The reference starts the old scripted Python worker in that host. The
native branch creates the in-process Rust worker. All child processes,
including console hosts, count toward the totals. The collector is outside
the measured tree. Timing starts at process creation and again at READY.
Cold means one new process, with no deliberate cache eviction. Reported
CPU is cumulative through the final result. Wall times include the
scripted one-second wait for each simulated observation.

Run `qa/bench_ui_demo.py --drive --reference EXE` and separately
`qa/bench_ui_demo.py --drive --rust EXE` under the guard. This tests the
Agent boundary after MCP admission, without the JSON-RPC connection,
the desktop UI or the real driver. Each worker completed one cold and
two warm tasks. Each task reads the simulated window, declines a click,
pauses, resumes, reads again and finishes with two steps. The test checks
event IDs, event order, prompt text, rejection, empty error content, task
summary, absence of unexpected children and clean teardown. It checks the
two additional native thinking notifications after a refusal and resume,
and the different wording of the simulated confirmation. No click is
accepted. Both hosts exited with zero leftover processes.

| Metric | [Reference](delta-drive-reference.json) | [Rust](delta-drive-rust.json) |
| --- | ---: | ---: |
| Launch to READY, ms | 37.865 | 38.399 |
| Launch to first response, ms | 526.836 | 38.971 |
| First request to response, ms | 488.968 | 0.568 |
| Warm response median, ms | 5.949 | 0.310 |
| Warm completion median, ms | 2107.493 | 2014.510 |
| Close, ms | 14.014 | 6.050 |
| CPU, ms | 656.250 | 31.250 |
| Final private bytes | 32112640 | 3796992 |
| Final working set, bytes | 64454656 | 20008960 |
| Sum of peak commit bytes | 41381888 | 3817472 |
| Processes / threads / handles | 4 / 17 / 511 | 2 / 9 / 232 |
| Bytes read / written | 4709259 / 9912 | 2655 / 4791 |

## Reversed picker order

To check the [initial picker regression](README.md#matched-host-measurements),
the order on the new binary was picker reference, Demo Drive Rust, Demo
Drive reference, picker Rust. Both picker variants check the same 63
ordered names from a synthetic 192-entry directory. Warm figures summarize
31 parses inside each worker. The old release staged both helper modules.
Reproductions after trimming the package use the same staged interpreter
with the name filter from the checkout. No driver is launched.

| Metric | [Reference](delta-picker-reference.json) | [Rust](delta-picker-rust.json) |
| --- | ---: | ---: |
| Launch through first result, ms | 1747.483 | 41.983 |
| Request through first result, ms | 67.406 | 0.820 |
| First parse, ms | 0.287 | 0.503 |
| Warm parse median, ms | 0.157 | 0.274 |
| Warm parse p95, ms | 0.353 | 0.423 |
| CPU, ms | 109.375 | 46.875 |
| Final private bytes | 12840960 | 3678208 |
| Processes / threads / handles | 4 / 15 / 430 | 2 / 8 / 232 |

The launch penalty followed the first run in both orders. This does not
identify the cause. The Rust parser was slower in all three parse-only
metrics here. The additional validation and the old worker's separate
interpreter startup are included where applicable. Neither order is
sufficient to pass the release gate.

## Settings status

Run the ignored `doctor::settings_bench::measure_packaged_settings` once
per variant with the staged `VAYUN_TEST_BRIDGE`, `VAYUN_TEST_LOCATE_CASE=torch`
and `VAYUN_TEST_STATUS=before` or `after`. In the stock x64 package without
the optional backend the status line matched, SHA-256
`7e79655cb2c8a49e5293eedb1ac44190810b0fa89049b6ab5a2bf21d3883c4df`.
The first full probe took 10,886.103 ms. The native status check took
3.071 ms with a median of 2.054 ms and p95 of 2.961 ms over 31 warm calls.
The reference is a one-shot probe. There is no warm Python loop. The
total guarded job peaks including Cargo were 682.8 and 123.5 MiB. Neither
path loads model weights. This is a measurement of the selected status
message only. It does not replace the full runtime import diagnostic.

## Windows staging and checks

The earlier installed build came from `07b38d43`. Both staged binaries
used `scripts/build-windows-app.ps1 -WithRuntime -NativeDrive`. All paths
here refer to unpacked release output before NSIS writes its marker.

| Bytes | Installed source build | Candidate |
| --- | ---: | ---: |
| Desktop executable | 13570560 | 13792256 |
| Python source files | 1716453 (108) | 1708955 (106) |
| Sum of these two parts | 15287013 | 15501211 |

The executable grew by 221,696 bytes and the removed files saved 7,498.
The net increase is 214,198 bytes for those two parts, excluding licenses,
launcher, shared runtime and other assets. The space gate is still open.
This build stayed in staging. Its SHA-256 was
`625b3fa066aacb0a698e9bc2c3a5cc79511fa41a79cede07b07047d9c1675249`.

All 106 staged modules matched the checkout by SHA-256. The path
check found no profile or checkout path. The staged interpreter ran
`scripts/check_runtime.py` with the packaged bridge. Agent dependencies,
cloud voice and Qwen packages loaded offline. No helper or live service
was invoked for the stream check. The installer hook now removes both
obsolete sources on update. An actual upgrade of this build, portable
preview, non-Windows builds and a clean VM remain unverified.

The same Cargo suite as in [the previous round](README.md#checks-on-the-windows-checkout)
reported 687 + 27 + 1 + 22 + 15 passes and 12 ignored library cases on
the final run. Clippy with warnings denied passed. The Windows bundle
unit file passed 9 tests. `python -B -m unittest discover -s scripts/tests`
ran 232 with 39 skipped and no failures. The log retains the interrupted
Demo regression, invalid Cargo filter invocation and deferred-mode
regression. The initial preview filter matched zero tests. The corrected
filter exposed the stale mode, and the final full run included that case.
The previous TypeScript and Python bridge results still apply to unchanged
sources. No live tests, hosted Cloud Handoff or real local model checks
were run.
