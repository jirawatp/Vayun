# Windows migration check 18

This round joins the first wave of Phase 1 work, from `8591d05b` to
`c0d9ffb`. In the `native-runtime` build every request now reaches a Rust
worker or a sentence that names the setting, model or launcher variable in
its way. That build has no path to Python. The installed application and the
default installer are unchanged.

## What changed

| Area | Now in Rust |
|---|---|
| Choice of a worker | [One selector](../../src-tauri/src/app/handoff/route.rs) reads the saved settings first. A launcher variable can only turn a route off or name another of its profiles. [Every refusal](../../src-tauri/src/app/handoff/refusal.rs) has its own text. |
| Bar | Act, Guide and Dry run with hosted models, Custom servers, Qwen Omni and Gemini Live. Guide marks. The last conversation goes on with another model or mode after a question that names both. |
| Running task | A pause, a hold and a change of the request share [one arbiter](../../src-tauri/src/native_agent/holds.rs). The input counter also sees touch and pen. |
| Windows apps | List, open and bring forward apps, every key chord, text over several lines, paste, wait. |
| Other agents (MCP) | Hosted Handoff in all modes, Private Act and Guide, background tasks without launcher variables. |
| Voice | A voice worker beside the task worker. [One session core](../../native/voice-session) with the rules of the Python session, not yet used by the app. The [provider sessions](../../native/realtime) can hear the task and take one approved picture a sentence. |
| Safety | The same tables check Python and Rust. Key redaction and event scrubbing follow Python. |

## Checks

All of it ran in a Linux container. The Windows code was compiled for
`x86_64-pc-windows-gnu` and its tests ran under Wine 9. That is not a
Windows result.

| Suite | Result |
|---|---|
| Clippy: native runtime and default build for Windows, Linux build | Passed |
| Application library under Wine | 1,497 passed, 24 ignored |
| Application library, binaries and integration tests on Linux | 1,146 passed, 8 ignored |
| Crates `realtime`, `voice-session`, `speech`, `vision` | 199, 485, 51 and 50 passed |
| Phase checker | 10 passed, 1 ignored |
| TypeScript and Vitest, all 32 files | Type check passed, 1,391 passed |
| Python bridge | 5,976 passed, 237 skipped, 2 expected failures |
| Repository scripts | 353 passed, 7 skipped |

Of the names in round 17, three are gone because the tests were renamed when
the rule they check became wider. No earlier test changed its result.

One Agent test failed once and then passed. A real touch of the pointer on
the test desktop paused its worker in between. The test now allows for that.

## Not done

- The app opens voice for talk only. A task ends the conversation.
- Hosted and realtime task models get window captions and no pictures.
- Private mode with a hosted model, Private mode in the background, and
  background work with a model that takes no pictures are refused.
- Reads of the accessibility tree, and the area mode of `watch_and_click`.

## Not checked

- Windows itself: the MSVC build, the job guard and any package.
- A provider, key, microphone, speaker, screen or real input. The request
  forms come from the Python bridge and met only scripted servers.
- Speed and resource use. The phase comparison follows the migration.
