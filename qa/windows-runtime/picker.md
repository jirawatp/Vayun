# Validating the Windows picker and trimming the runtime

The same [Windows guard](sprig-jobs.csv) limited each process tree to
10% CPU, 1,920 MiB aggregate committed memory and one build worker. No
overlapping jobs, cache flushing, antivirus exclusions, live windows,
model calls or simulated input to the desktop.

## Selection without a JSON tree

On Windows only the picker uses the direct decoder on a dedicated
input-disabled driver session. It validates both session IDs, request
number, version, field uniqueness at every depth, bounds, app identities,
stop list and platform. Even ignored metadata must pass duplicate-key
checks. Standalone pointer notices can be skipped. Only running application
display names survive parsing, in their original order. This comparison
does not start the driver or measure real enumeration.

Run the [same script](../bench_picker.py) separately with `--reference EXE`
and `--rust EXE` in that order. The release library test executable SHA-256
was `1f09f559b626aae3e8f7aa2e74880ee34e5d062307adbc79232497a83c732aa9`.
The staged reference interpreter imports the checkout filter. The same
192 rows must return the same 63 names. The Rust timing now includes
validating the complete protocol envelope around the result. The Python
filter sees just the result. Each measurement uses one new process and
31 warm parses. The launcher-inclusive result is sensitive to run order,
as shown in the [previous comparison](drive.md#reversed-picker-order).

| Metric | [Python](sprig-picker-reference.json) | [Rust](sprig-picker-rust.json) |
| --- | ---: | ---: |
| Launch through first result, ms | 1282.076 | 36.884 |
| First request from ready host, ms | 84.713 | 0.607 |
| First parse, ms | 1.008 | 0.355 |
| Warm parse median, ms | 0.197 | 0.147 |
| Warm parse p95, ms | 0.339 | 0.211 |
| Cumulative CPU through warm results, ms | 125.000 | 31.250 |
| Final private bytes | 12836864 | 3543040 |
| Sum of peak commit bytes | 12881920 | 3567616 |
| Final working set, bytes | 40402944 | 19017728 |
| Processes / threads / handles | 4 / 15 / 430 | 2 / 8 / 232 |
| Bytes read / written | 708878 / 30429 | 22417 / 2628 |

The previous Rust parser's warm median and p95 were 0.274 and 0.423 ms.
The new sample improves both. This is one synthetic pair and does not
satisfy the full release gate.

## Unpacked package size

[Component totals](sprig-sizes.json) compare the installed release from
`07b38d43` with the new desktop staged by
`scripts/build-windows-app.ps1 -WithRuntime -NativeDrive`. Run
`qa/compare_windows_runtime.py --before INSTALLED --after STAGING`
with absolute paths under the guard. The tool follows the bundle input
list, including 33,390 retained files and 15 removed files. It does not
enumerate the person's profile. The first attempt counted a driver-created
cache under the development target. That directory is absent from the
runtime input. The corrected comparison uses `build/runtime` and checks
each staged file length. The report excludes caches, the installer, the
uninstaller, filesystem allocation overhead and optional user downloads.
The existing Rust MCP executable is identical for the two samples.

| Bytes | Installed | Staged | Difference |
| --- | ---: | ---: | ---: |
| Desktop | 13,570,560 | 13,786,112 | +215,552 |
| Python runtime and bundled dependencies | 492,569,209 | 491,424,811 | −1,144,398 |
| Python bridge including provider catalogue | 1,719,004 | 1,711,506 | −7,498 |
| Third-party notices | 2,567,188 | 2,618,542 | +51,354 |
| MCP, capture helper, LICENSE and NOTICE | 3,018,608 | 3,018,608 | 0 |
| **Total** | **513,444,569** | **512,559,579** | **−884,990** |

The isolated release desktop SHA-256 was
`dec2cf9a08d61abd3f9746d6d63b9b0017bfbfd0baa227fa631c660400b975fc`.
The already prepared runtime was trimmed by moving the 13 exact files
to backup outside both generated trees and checking hashes. The build
script now excludes them from fresh Windows runtimes. They are nine
CPython self-test extensions and four static or import libraries for NumPy
and Sherpa ONNX. No runtime DLL, production extension or license was
removed. The staged runtime import check passed, including the voice
dependencies. The 106 retained bridge modules matched the checkout by
hash. The individual desktop executable is larger even though the sum is
smaller. Installer compression and a clean boot are separate measurements.

## Windows Desktop and MCP

These are real desktop and stdio processes in disposable Demo profiles.
The controls, fake model and Dry run of `qa/bench_remote_demo.py`
were used with `--exe`, `--mcp` and a fresh `--out` path. The installed
reference ran first, followed by the staged desktop after 34 seconds.
Each instance waited over 31 seconds before launching the identical
MCP binary. Startup times exclude that artificial gap. Each side completed
nine distinct tasks, with four displayed steps, two simulated reads and
no approval handler. Neither sampled a Python worker or driver. No live
Cloud Handoff, capture, external model, real key or pointer input was used.

| Metric | [Installed](sprig-app-before.json) | [Staged](sprig-app-after.json) |
| --- | ---: | ---: |
| Desktop launch to endpoint, ms | 10938.695 | 12916.473 |
| Launch to process birth, ms | 2.153 | 1634.680 |
| Endpoint after process creation, ms | 10930.000 | 11199.452 |
| MCP launch through idle, ms | 977.641 | 1253.042 |
| First task, ms | 1494.893 | 2072.138 |
| Eight warm tasks, median ms | 1195.722 | 1191.887 |
| Eight warm tasks, p95 (maximum) ms | 2372.955 | 4154.306 |
| MCP close, ms | 5.078 | 4.827 |
| Cumulative CPU, ms | 3500.000 | 3671.875 |
| Warm task CPU, ms | 1625.000 | 1609.375 |
| Sampled peak private bytes | 208035840 | 203882496 |
| Peak commit sum, bytes | 216412160 | 211759104 |
| Final working set, bytes | 422404096 | 421335040 |
| Last processes / threads / handles | 8 / 207 / 3566 | 8 / 207 / 3566 |
| Read / write bytes at last sample | 5309744 / 5488514 | 5236750 / 5745650 |
| Leftover processes | 0 | 0 |

The warm median, memory, read volume and close improved in this pair.
Desktop launch, MCP to idle, first task, upper tail, total CPU and write
volume regressed. Most of the desktop launch difference occurred before
the process started. This does not explain the entire difference or
identify the cause. The first-run and order effects, one pair and eight
warm samples are insufficient to establish parity. No cutover based on
these results.

## Checks

The [same Rust suite](README.md#checks-on-the-windows-checkout) printed
691 + 27 + 1 + 22 + 15 passes, 12 manual tests ignored. Clippy with
warnings denied passed. The scripts suite ran 233 with 39 skipped and no
failures. It covers exact runtime removals, retained DLLs, similarly named
files, the source package, platform-specific rules and the installer hook.
The UI and bridge sources were unchanged from the previous test runs.
No new live desktop, voice, hosted model, private-mode task, clean VM,
cross-platform, GPU, NSIS upgrade or downgrade test was performed.
