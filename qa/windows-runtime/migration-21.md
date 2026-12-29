# Windows migration check 21

This round gives the native build what an [audit of the Python version](next/parity.md)
found missing. Six streams were written side by side, joined with the element
lists of [round 20](migration-20.md) and then reviewed from three sides: input
and speech, what leaves the PC, and sameness with Python. Nothing was
installed, nothing ran on Windows, and no provider, key, microphone, proxy or
real screen was used.

## What changed

| Area | Now |
|---|---|
| Background mode | Your mouse and keyboard no longer pause it. A step that needs them asks for itself, brings its app forward and gives the front back with one polite request. |
| Hands | 2.0 s to move off the button after Allow, Run or Resume, then 0.5 s for a movement that goes on, as in Python. Input still waits until your hand rests for 400 ms. |
| Guide and dry run | Guide uses the model's own words with a circle on the place. A dry run may have one approved look, so its plan can be judged. Neither pauses for your hands. |
| Follow up | Works after Stop, No, a failure and a change of model, always after a new question that shows what goes along. Requests may have 16 KiB. |
| MCP client | `run_task` can ask its questions in the client again. When in doubt a question stays in Vayun. |
| Screen | A read of one whole display, numbered controls beside each picture, and store apps such as Calculator. |
| Hosted services | HTTP proxies of the person, a Custom server on plain `http` with warnings, and the language code for Gemini voice. |
| Early start | "Start while I am still speaking" opens the bar with the first words. The model, the capture and the questions wait for the whole sentence. |
| Logs | `VAYUN_RUN_LOGS` writes times, kinds and lengths of a task, never words. |

Of the 23 gaps, 22 are closed. Gap 23, the classic agent in more places, stays
out by decision. Two are closed in part: SOCKS proxies and proxy scripts are not
supported and say so, and the run logs have no lines about a spoken sentence.

## What the reviews changed

- An answer of a model that proposes nothing no longer ends the task. The model
  hears one fixed sentence, and the fourth such answer in a row ends it.
- The limit of 40 counts requests to the model, as Python did. Looks after an
  input had counted too, so a task ended after 19 inputs instead of 37.
- Speech is asked about again right before the first input of a step.
- An edit that ran stays counted when only the look after it fails.
- Words of a model or a window stay inside their quotes, and signs that show
  nothing cannot split a risky word past the warning.
- An app that a model names after it read a window is asked about only in Vayun.
- A request said while a task ends reached the page too early and was dropped
  with "Not started". Voice now hears of the end first, and its answer waits for
  the page.

## Checks of the joined version

All of it ran in a Linux container on `c76bb24`. The Windows code was compiled
for `x86_64-pc-windows-gnu` and its tests ran under Wine 9. That is not a
Windows result.

| Suite | Result |
|---|---|
| Clippy: native runtime and default build for Windows, Linux build | Passed |
| Application library under Wine | 2,526 passed, 26 ignored |
| Application library, binaries and integration tests on Linux | 1,608 passed, 8 ignored |
| Crates in `native/` | 800 passed, 1 ignored |
| TypeScript and Vitest, all 35 files | Type check passed, 1,493 passed |
| Python bridge | 5,997 passed, 237 skipped, 2 expected failures |
| Repository scripts | 420 passed, 7 skipped |
| PowerShell tests of the package, in PowerShell 7 on Linux | 8 of 10 passed. `test_stage_windows_native_deps.ps1` and `test_package_windows_demo.ps1` need Windows |

The names of 8,508 tests were compared with all branches: none is lost. No test
of a question, pause, stop, scope or Private mode was removed or loosened.
`b6748ae`, `1f2f49d`, `c8da0ba`, `4b06bf1` and the commits from `274e0ac` to
`25645bd` are not green by themselves. The commits after them fix that.

## Stricter than Python

These are choices, not gaps. Each can be changed if the owner prefers.

- A window comes forward only once your hand rests, also in Act and Drive.
- Three cases of the pause by hand stop more often than Python did.
- An early start never lets the model act on half a sentence.
- A step that the model proposes clearly but that is not allowed ends the task.
  Python answered "Not run" and let the model go on.
- The first look at an app that the request names still takes one of the 40.

## Not checked

Everything on [the list for Windows](next/windows-checks.md), the MSVC and release
builds, the hosted check `windows-desktop.yml` and `scripts/test-live.sh`.
