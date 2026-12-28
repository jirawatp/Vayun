# Windows migration check 19

This round joins three streams, from `c0d9ffb` on: window pictures for hosted
models, the desktop driver in Rust, and the Windows package without Python
and C#. The standard Windows build script now makes that package. Nothing was
installed, and no installer was built on Windows yet.

## What changed

| Area | Now |
|---|---|
| Pictures for hosted models | A chat model that takes pictures, Qwen Omni and Gemini Live see the window you approved, after a question that names provider and model. A server that takes none gets captions. |
| Private mode and background | Both work with hosted models. One worker is bound to the one picked app. Tasks from other agents can use Qwen Omni and Gemini Live. |
| Desktop driver | [A second mode of `vayun.exe`](rust-driver.md) reads, captures, clicks, scrolls, drags and types. No C# program starts in the `native-runtime` build. |
| Package | `scripts/build-exe.ps1` builds the app with `native-runtime`. The package has no interpreter, no .NET file and no driver folder. An update and an uninstall remove the whole old `bridge\runtime` folder, PyTorch included. |
| Comparison of phases | [A kit](phase-bench.md) that runs two builds in turns on one PC. To pass, a value has to be better. |

A plain Cargo build on Windows, without `native-runtime`, still has the old
start of the Python worker and of the C# driver. The files for both are no
longer in the package. That code goes in a later round.

## Checks

All of it ran in a Linux container. The Windows code was compiled for
`x86_64-pc-windows-gnu` and its tests ran under Wine 9. That is not a
Windows result.

| Suite | Result |
|---|---|
| Clippy: native runtime and default build for Windows, Linux build | Passed |
| Application library under Wine | 1,889 passed, 26 ignored |
| Application library, binaries and integration tests on Linux | 1,408 passed, 8 ignored |
| Phase checker and package rules | 11 passed, 1 ignored |
| TypeScript and Vitest, all 32 files | Type check passed, 1,391 passed |
| Python bridge | 5,973 passed, 237 skipped, 2 expected failures |
| Repository scripts | 415 passed, 7 skipped |
| PowerShell tests of the package, in PowerShell 7 on Linux | 7 of 9 passed. Two need Windows: `test_stage_windows_native_deps.ps1` and `test_package_windows_demo.ps1` |

The crates in `native/` did not change in this round, apart from the phase
checker. Fewer bridge tests ran than in round 18 because the C# helper and
its tests are gone.

## Not done

- Voice that controls tasks is on its own branch until its review ends.
- The app does not read lists of controls (UI Automation) yet, so background
  work still needs a model that takes pictures.
- The area mode of `watch_and_click` does not start the Rust stream yet.
- A mode for visible pixels only, and its proof.
- Speed and resource use. That work follows the migration.

## Not checked

Everything in the lists of [the driver](rust-driver.md#what-needs-real-windows)
and of [the comparison kit](phase-bench.md), the MSVC build, the installer,
an update from a version with Python, and any provider, key or real input.
