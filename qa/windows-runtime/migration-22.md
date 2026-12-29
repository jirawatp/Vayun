# Windows migration check 22

This round leaves one Windows app. Until now Cargo built two: the one that
ships, behind the feature `native-runtime`, and an older one that could still
start a Python worker or the C# driver. The older one is gone. Four streams
worked side by side, were joined and then reviewed twice: for safety and
sameness, and for the package, its scripts and the guides. Nothing was
installed and nothing ran on Windows.

## What changed

| Area | Now |
|---|---|
| Choice of the build | Windows itself decides. The features `native-runtime` and `native-drive` are gone and `default` is empty. The dependencies on Linux and macOS are the same as before. |
| Windows code | No process worker, bridge folder, interpreter search or check of the C# driver. The code that macOS and Linux need for the bridge is compiled only there. |
| Package | Eight files. `vayun_vision.dll` and `vayun_speech.dll` are out, because only the Python worker loaded them. An update deletes old copies. |
| Proof of the package | The finished program is searched. It must hold the two switches of its own driver and none of 21 names that only the old versions had, and it must not be the offline Demo. |
| Bridge | `bridge/windows` is gone. The Python bridge of macOS and Linux is unchanged. |
| Comparison kit | Both original versions are still built from their own commits with their own scripts. |
| GitHub jobs | `core-windows` runs one test command. `core` now installs what its script tests import. |

What `vayun.exe` can still start or load: itself as the driver, WebView2, the
two pinned speech libraries after a hash check, an app or link the person opens,
and `curl.exe` of Windows for the update check, which is off by default.

## What the reviews changed

- The first inspection of the program accepted the offline Demo as the app. It
  is now refused, with a test.
- The library's test build for macOS had been broken by the join. No job here or
  on GitHub compiles it, so only the review saw it.
- The GitHub job `core` would have failed on every pull request, already before
  this round, because two script tests import a package it did not install.
- The steps to build the Phase 2 original did not work and are written out now.
- The guides said to compile under the job runner, whose memory limit is lower
  than what the compiler needs.

## Checks of the joined version

All of it ran in a Linux container on `e27e10f`. The Windows code was compiled
for `x86_64-pc-windows-gnu` and its tests ran under Wine 9. That is not a
Windows result.

| Suite | Result |
|---|---|
| Clippy: Windows app, its two small programs, Linux build | Passed |
| Application library under Wine | 2,461 passed, 24 ignored |
| Application library, binaries and integration tests on Linux | 1,572 passed, 8 ignored |
| Crates in `native/` | 793 passed, 1 ignored |
| TypeScript and Vitest, all 35 files | Type check passed, 1,493 passed |
| Python bridge | 5,997 passed, 237 skipped, 2 expected failures |
| Repository scripts | 352 passed, 7 skipped |
| PowerShell tests of the package, in PowerShell 7 on Linux | 8 of 10 passed. `test_stage_windows_native_deps.ps1` and `test_package_windows_demo.ps1` need Windows |
| Library and its tests for macOS on Apple silicon | Compiled only, not linked or run |
| Integration tests under Wine, on the join before the reviews | 25 of 26 passed. The last one needs `curl.exe`, which this Wine lacks |

There are fewer tests than after round 21 because the code they tested is gone.
The names were compared: 119 left or changed on Windows, 52 are new. A test of a
question, pause, stop, limit or Private rule went only where a test of the same
rule exists on the path that stays. The safety review compared the source after
macro expansion, module by module, and found no lost rule.

## Size

Built with the GNU tools, without symbols. These are not the numbers of a build
with MSVC.

| Program | Round 21 | Now |
|---|---:|---:|
| `vayun.exe` | 20,836,352 | 20,642,816 |
| `vayun-mcp.exe` | 18,664,960 | 21,370,880 |
| `vayun-mcp.exe` without unreachable code | 2,364,416 | 2,325,504 |

The GNU linker keeps whole object files, so the second row says little about
MSVC. The app is far above the 15,017,472 bytes of the Phase 1 original, which
MSVC built. The [optimization round](next/optimize.md) starts there.

## Known limits

- On Windows no money is reserved before a voice reply. Two copies of Vayun can
  each pass the hourly limit by about one reply. This is older than this round.
- `build-exe.ps1 -NativeRuntime` without `-BuildInputs` can pack a launcher or
  page from an earlier build. The checklist always passes `-BuildInputs`.

## Not checked

The MSVC and release builds, the installer, Windows PowerShell 5.1, every GitHub
job and everything on [the list for Windows](next/windows-checks.md). The macOS
tests did not run on a Mac.
