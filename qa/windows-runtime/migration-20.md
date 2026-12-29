# Windows migration check 20

This round joins four streams, from `559112a` on: voice that controls tasks,
lists of controls, the area mode with the local search inside a task, and the
cases of the old Windows driver. Nothing was installed, nothing was built on
Windows, and no provider, key, microphone or real screen was used.

## What changed

| Area | Now |
|---|---|
| Voice | Gemini, GPT Realtime, OpenRouter and Qwen start, change, pause, resume and stop a task, and answer a question when you switched that on. Voice has a worker beside the task. Two reviews found and fixed 14 problems. |
| Lists of controls | MCP Drive reads the controls of a window again, with roles, states and values, and acts on them by number. A model without pictures can work from such a list, also in the background. |
| Area mode | `watch_and_click` can follow a block inside an area you agreed to, with pictures from `vayun.exe --desktop-stream`. A task model may propose `locate` and `watch_and_click` in the middle of a task. |
| Visible pixels only | A setting for Windows that asks no app for its controls. The driver of such a session does not offer the call. Its proof is still being extended. |
| Cases of the C# driver | [One table](driver-cases.md) says for each old case which Rust test covers it. `.github/workflows/windows-desktop.yml` runs the real desktop tests on a hosted Windows runner. It has not run yet. |

## The original build of Phase 2

`1914c1e5168b2acd054f0b2a4dd48a9870348100` is the version immediately before the
first C# removal: every Phase 1 route is in Rust, its native package has no
Python, and it still has the C# driver. [The comparison](phase-bench.md#phase-2)
builds it. Its own checks:

| Suite | Result |
|---|---|
| Clippy, three builds | Passed |
| Application library under Wine | 1,739 passed, 24 ignored |
| Application library, binaries and integration tests on Linux | 1,187 passed, 8 ignored |
| Crates in `native/` | 795 passed, 1 ignored |
| TypeScript and Vitest, all 34 files | Type check passed, 1,453 passed |
| Python bridge | 5,996 passed, 237 skipped, 2 expected failures |
| Repository scripts | 431 passed, 7 skipped |

Two tests had failed before that, both of the tests' own making: an old
wording, and three tests that took the same three socket places at once.

## Checks of the joined version

All of it ran in a Linux container. The Windows code was compiled for
`x86_64-pc-windows-gnu` and its tests ran under Wine 9. That is not a
Windows result.

| Suite | Result |
|---|---|
| Clippy: native runtime and default build for Windows, Linux build | Passed |
| Application library under Wine | 2,216 passed, 26 ignored, 1 failed |
| Application library, binaries and integration tests on Linux | 1,499 passed, 8 ignored |
| Crates in `native/` | 796 passed, 1 ignored |
| TypeScript and Vitest, all 34 files | Type check passed, 1,455 passed |
| Python bridge | 5,993 passed, 237 skipped, 2 expected failures |
| Repository scripts | 419 passed, 7 skipped |
| PowerShell tests of the package, in PowerShell 7 on Linux | 8 of 10 passed. Two need Windows: `test_stage_windows_native_deps.ps1` and `test_package_windows_demo.ps1` |

The failed test is `a_local_plan_of_the_bar_makes_no_accessibility_call`. Its
window had lost the front to another one while two full suites shared one
display. Alone it passed three times out of three. The cause is still open.

## Not done

- A second look at the joined parts, for safety and for sameness with Python.
  Done on 29 December 2026 for element lists, Visible pixels only and the
  local tools: 14 defects fixed, 2,237 Windows tests passed under Wine and 26
  were ignored. The joined voice part had its reviews before.
- What an audit of the Python version found missing: Background mode pauses
  when you touch the mouse, has no step that takes over the mouse, and Guide
  does not use the model's own words. Twenty smaller points follow.
  Done in [round 21](migration-21.md).
- Start of a task while you still speak. Done in round 21.
- The start of the Python worker and of the C# driver in a plain Cargo build.
- Speed and resource use. That work follows the migration.

## Not checked

Everything in the lists of [the driver](rust-driver.md#what-needs-real-windows),
[the driver cases](driver-cases.md) and [the comparison kit](phase-bench.md),
the MSVC build, the installer, an update from a version with Python, and any
provider, key or real input.
