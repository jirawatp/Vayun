[← Vayun](../README.md) · [All guides](README.md)

# Moving Vayun to Rust

The Windows installer builds both entry points from the same native MCP
implementation. `scripts/build-windows-mcp.ps1 -Stage` copies the release
launcher into `build/launcher/`. The packager maps it to `vayun-mcp.exe`
alongside the desktop program. A profiler build cannot be staged. This
changes the stdio client footprint independently of the task worker.
The launcher build now clears both desktop resource maps with the isolated
Tauri overlay and checks the PE header, build paths and profiler marker in
PowerShell. It needs no checkout interpreter. Run
`scripts/tests/test_windows_artifact.ps1` for synthetic checks without
launching a binary. The [standard Windows build](building.md#windows-setup-exe)
needs no interpreter either.
See the [Windows measurements](../qa/compact-drive/README.md).

**Status — the Windows package holds no Python and no C#. The exit gates of Phase 1 and Phase 2 are not passed yet.**
The standard installer is built with `native-runtime` and
[ten native files](privacy.md#windows-package-contents). No clean Windows VM has run it
yet, and the comparisons with the original versions are not recorded. macOS and Linux keep the Python bridge.
Start with Windows. Remove **all Python first, then all C#, then TypeScript and the WebView**.
Complete functionality, privacy checks and dependency removal in that order
for each phase. Freeze the original build immediately before each phase.
Compare it directly with the completed phase. Keep intermediate results
for diagnosis only. Finish removing Python before tuning Phase 1. Keep
the installed build until every performance and resource gate passes.

### Isolated native Windows development package

The `native-runtime` Cargo feature includes `native-drive`. The standard Windows
installer is built with it. This section is about a second, separate Windows
package for tests in an empty virtual machine. The [native package report](../qa/windows-runtime/native-package.md)
tracks the two independently. The [03 and 04 measurements](../qa/windows-runtime/surface-04.md)
include separate cold and warm results and the process-count failures.
The [04 and 05 comparison](../qa/windows-runtime/surface-05.md) covers
checked Handoff, directed gestures, prompt expiry and additional
process-count evidence. The [05 and 06 comparison](../qa/windows-runtime/surface-06.md)
covers Private first look, local Guide, background keyboard input and
the worker that stopped before timing. The [07 results](../qa/windows-runtime/surface-07.md)
cover local Agent editing, separate origins and diagnostic timings.
Installation remains on hold. Complete the Python migration before
tuning performance across the full application.

Both Windows build entry points now accept `-NativeRuntime -Name native-runtime-12
-DepsName native-deps-01` in PowerShell 7. Substitute an unused stage number
and the reviewed local dependency set. The app script stages the desktop.
The EXE script stages and bundles an isolated QA installer. Give it
`-FromStage` to verify and use a previous stage instead. `-BuildInputs`
refreshes frontend, MCP and native library outputs offline
before staging. It cannot accompany `-FromStage`. These routes reject
`-Install`, compatibility options, mismatched versions and invalid stage
names. See the [offline checks](../qa/windows-runtime/migration-11.md).

The development checkout now includes a [Rust Windows job runner](../native/guard/README.md).
Each invocation limits a single process tree and checks resource headroom.
After bootstrapping it, native checks and builds can run under the same
limits without the checkout interpreter. Do not run jobs in parallel.

The two pinned speech libraries come from
[`provision-windows-native-deps.ps1`](../scripts/provision-windows-native-deps.ps1). With `-Name native-deps-01` it
writes them to `build/native-deps-01`, from the pinned wheel or from a copy given with `-Wheel`. The native
packager's `-DepsName native-deps-01` selects those two inputs. An empty machine needs nothing else for them.
The [dependency stager](../scripts/stage-windows-native-deps.ps1) can copy the same two files out of a
reviewed native snapshot on a local disk instead, without a network. Both check the closed inventory, file lengths and
SHA-256 pins. The remaining resources must still be provided by the current build.

After staging the ordinary Windows release inputs and WebView distribution,
run the offline [packager](../scripts/build-windows-native-runtime.ps1)
with the Rust guard. Use an idle release cache. Choose unused names.

```powershell
$PowerShellPath = (Get-Command pwsh.exe).Source
& build/rust-guard/debug/vayun-guard.exe --idle --suite native-stage -- $PowerShellPath -NoProfile -NonInteractive -File scripts/build-windows-native-runtime.ps1 -Name native-runtime-08 -UseReleaseCache -DepsName native-deps-01
```

The script snapshots
its previous desktop files, applies the native-only Tauri configuration,
verifies the compiled features, restores the previous executable and stages
an allowlist under the new build directory. It refuses an existing destination.
Neither the staging
command nor the audit installs an application or modifies a client.

For a fresh native build the [notice writer](../scripts/windows-native-library-notices.ps1)
uses the offline Rust and npm graphs plus the reviewed native components.
The attribution for the adapted Windows driver code and the ONNX Runtime [licence](https://github.com/microsoft/onnxruntime/blob/v1.28.2/LICENSE)
and [third-party notices](https://github.com/microsoft/onnxruntime/blob/v1.28.2/ThirdPartyNotices.txt)
are pinned in the checkout. The build writes a new
`THIRD_PARTY_LICENSES.txt` and a separate `native-notices.sha256`
receipt inside `build/<Name>-work`. No compatibility licence list is
needed. A fresh stage can be audited with `-AuditOnly` using the same
name and dependency selection. The independent
[Rust audit](../native/phase-check/README.md#offline-windows-package-checks)
also checks the closed inventory. Archived package 07 predates the
new receipt. [Package 11](../qa/windows-runtime/migration-11.md#native-windows-build)
passed the full inventory check of its time, with 17 files and the C# driver, and produced an isolated QA installer.
No package with the ten-file inventory has been built on Windows yet, and none was qualified in a clean VM.

For clean Windows VM qualification, the [separate installer entry point](../scripts/build-windows-native-installer.ps1)
takes the same stage and optional dependency name. Its default is to
prepare a configuration and desktop copy only. Pass `-Bundle` to
request an NSIS build in a fresh work folder for that stage. Both paths
require the native inventory audit and both receipts first. The
packager removes inherited resource keys and maps exactly the 9 assets
from the verified stage, besides `vayun.exe` itself. It places the verified desktop executable in
a separate Cargo target folder. It checks the generated NSIS file list,
source paths, hook and installer identity before reporting a candidate.
The local Tauri CLI, cached NSIS
tools, PowerShell 7 and the system WebView runtime are prerequisites.

This is a qualification path for an empty installation directory in a
disposable VM. Do not use it to upgrade an existing installation. The
installer product name and identifier include the stage name to keep
the uninstall entry separate. The pre-install hook refuses a nonempty
destination. The application itself retains the normal runtime identity,
so this installer needs a disposable machine with no personal data. The generated NSIS
contents and behavior still need verification on a clean Windows VM.

In this package the following restrictions apply.

- A rejected request stops in Rust. The application cannot spawn a Python
  task worker, follow `VAYUN_BRIDGE_DIR` or select a driver outside its own executable.
- The local bar offers foreground Act, Guide preview and Dry. [Selection](#choosing-a-worker-in-the-isolated-build)
  reads the saved settings and says why a task has no worker. Act gets
  pictures when the local model is known to accept images. Each read and
  input has a separate confirmation. [Guide](#first-look-and-guide-on-the-local-windows-bar) names one step at a
  time, circles its place and looks again after each. It cannot send input.
  The experimental cloud Handoff flag remains off by default.
  [Private tasks](#private-visual-tasks-and-classic-on-windows) follow the
  saved Private mode. Classic still needs its own variable and a fresh request.
- Fresh typed foreground Act requests can use the selected built-in cloud
  task provider with separate local consent. The Decision Model key is
  independent. Cloud Handoff remains experimental.
- A saved background preference permits reads over an otherwise eligible
  silent MCP connection. `VAYUN_NATIVE_BACKGROUND_READ=0` disables that
  route. [Directed input](#directed-background-input-on-windows) follows
  the same preference and can be taken out part by part.
- A launcher-supplied `VAYUN_TASK_POLICY` restricts the bar to
  [one read-only task](task-policy.md#on-windows-x64) and its follow-ups, which share a conversation. The list in the
  policy decides about controls, pictures or both. Each read has a question of its own, in Act, Guide and Dry run. It
  must match the selected Private app and the selected keyless server on this PC, which can be a Custom one. No other
  view, app, model, late approval or second task can extend it. The worker's argument is `--task-policy App`, the same
  for each mode, so a follow-up in another mode stays with the conversation.
- Optional [local pause words](privacy.md#native-windows-development-package)
  have a separate tray gesture and physical consent prompt. The runtime checks
  its own speech models and driver files. Doctor reports unavailable features.
- [Cloud voice](live-voice.md) runs beside a bar task and beside MCP work. By speaking you can start, change,
  pause, resume and stop a task and, if you allow it in Settings, answer its questions.

The native Agent recognizes an unset or blank `VAYUN_AGENT`, `default`
and `jiuwen` as the usual planner. `classic` selects only the restricted
bar. An unrecognized name disables planner admission, including explicit
visual Handoff and task policy requests. A Drive request still has its own
admission and does not use the local planner.

An unanswered native approval expires after ten minutes or at the
current planner deadline, whichever comes first. The existing mailbox
wakes at that deadline. Input monitoring stays disarmed while waiting.
An expired Drive step returns `not_run` once and clears the observation.
An expired Agent request ends the task. A late answer grants no permission.

The image-only policy, local pause, Private visual Act and Classic bar cover
specific uses. General agent
tools, alternate provider combinations, live planning,
multi-step GUI-Actor tools, installed-client compatibility and clean-VM
qualification remain part of the Phase 1 exit gate.

### Choosing a worker in the isolated build

[One module](../src-tauri/src/app/handoff/route.rs) picks the worker for each
bar task, MCP Drive and MCP Handoff from the saved settings and the request.
It never replaces the requested mode. A task without a worker ends as failed
with one of [these reasons](../src-tauri/src/app/handoff/refusal.rs) and the
note "nothing changed". The reason names the setting, model or variable in the
way. Nothing is sent, no worker is stopped and Cloud voice stays on.

- **Provider first.** The saved task model decides between a local server, a
  hosted service, a Custom server, Qwen Omni and Streaming. A picture setting
  cannot change that.
- **Pictures.** A local model gets pictures for Act when its name is on a
  [short list](../src-tauri/src/app/handoff/sight.rs) of models that accept images. For other
  names set `VAYUN_LOCAL_VISUAL_AGENT=1`, or `0` for captions only.
  `VAYUN_NATIVE_HANDOFF_VISUAL` does the same for MCP Handoff. Any other local model gets the
  [controls of a window as text](#work-without-pictures), and so does a local model in Guide. A hosted or Custom model, Qwen Omni
  and Streaming get pictures for Act and Guide, as in Python, unless `VAYUN_HOSTED_PICTURES` is
  set to something else than `1`. See
  [pictures for hosted models](#pictures-for-hosted-models-on-windows).
- **Voice settings.** A saved voice, microphone, spoken approval or early start
  has no say. A conversation that listens stays on while a bar task, MCP Drive
  or MCP Handoff runs, and can hold it. The task starts once voice has
  answered, or pauses for you after two seconds without an answer. One that still
  connects stays on too, but no task waits for it. Only a switch that was clicked in
  the same moment, before voice began to open, is ended by a bar task or MCP Drive,
  and an MCP Handoff to a local model is refused then. A new key for
  the voice in use, another voice source, another reply language and a change
  to Demo end the conversation. Changing a voice setting ends no task.
- **Saved mode.** The mode of the request counts, not the saved one.
- **Private mode.** Act, Guide and Dry run keep to the picked app, with a local or a hosted
  model. Without pictures Act and Guide share the controls of that app only, as text. The next request can
  continue the last one after a new question. MCP Drive and MCP Handoff keep to
  the same app. A Handoff to a local model in Act or Guide uses the controls as text, except with a model that
  accepts images in a background window, and its questions appear only on this computer. No realtime task model
  runs here: the saved chat model does. See
  [one app for every worker](#one-picked-app-for-every-worker).
- **Send input directly to controls.** With this setting an Act task always uses
  the [background worker](#directed-background-input-on-windows), so it never
  takes the real mouse or keyboard. Local, hosted and realtime task models can plan it, also
  [without pictures](#work-without-pictures).
  Background mode uses this worker with or without the setting. Without it, a step there may ask to
  [take over the mouse and keyboard](#a-step-that-takes-over).
- **Pause on input.** Switched off, the worker gets `--no-pause-on-input` and
  is otherwise the same. A task policy keeps the pause on.
- **Demo.** It plays with any other settings, and still sends nothing.

These variables of the desktop process turn a route off with `0` or any other
value than `1`: `VAYUN_PRIVATE_VISUAL_AGENT`, `VAYUN_NATIVE_BACKGROUND_INPUT`,
`VAYUN_NATIVE_HANDOFF`, `VAYUN_NATIVE_CLOUD_HANDOFF`, `VAYUN_NATIVE_DEMO_DRIVE`
and `VAYUN_NATIVE_DRIVE`. `VAYUN_LOCAL_PREVIEW` and
`VAYUN_NATIVE_HANDOFF_PREVIEW` also select the single suggestion preview of a
local model with `1`.
The default Windows build keeps its opt-ins and the compatibility worker.

### One picked app for every worker

In Private mode Core puts `--private-app` and the exact name right after the kind of worker. That covers the
hosted workers, the planners in a background window and the Dry runs. The older local workers keep a flag of their own. Core is the
only one that can add it: a second name, a name in another place or behind another kind of worker stops the start.
The worker takes the name out of its arguments before it reads the rest, and keeps it until it ends.

The [session](../src-tauri/src/native_agent/session.rs) compares that name with each proposed step before a question,
and once more before the driver gets it. The driver compares it with the window. `private_drive::allowed`, which also
checks Private Drive, is the one rule for all of them. The planner refuses a plan that has a step for another app.
Such a task has no saved conversation, no checked plans and no list of apps, and of the saved notes only those of the
picked app. Changing the picked app or Private mode ends it, as with every worker.

### Work without pictures

Python gives every model the [accessibility tree](../bridge/openskydive_bridge/preamble.py) of the window and lets it
name an element by its number. In the `native-runtime` build a model that takes no pictures gets the same kind of
[list](../src-tauri/src/native_agent/desktop/brief.rs), from the bar and for an MCP `run_task`, in front and in one
background window. The driver reads it with UI Automation. If the app reports no controls, the model gets the text
that Windows recognizes in the picture, and the list says so. The same goes for a page that a browser has not prepared
yet, which is usual for the first read of Chrome, Edge and apps made with them. The next read has its controls.

| Rule | How it is kept |
| --- | --- |
| One approved window | The read is tied to the driver session, process, window, title, size and Private app, as a picture is. A background task keeps the window of its first read. The focus does not change. |
| A bounded list | Number, role, name, state, place and value, at most 12,000 characters. It says when something was left out. A menu, list or dialog that the app opened from that window is included only if the app reports it as a part of it. |
| Password fields | Only that there is one. Neither its value nor its length is read. |
| Numbers | They count for the read that gave them. Right before the input the driver finds the control again. If its name, role, state or place changed, or it is there twice, nothing goes out. |
| Input in the background | Only by a number of the read just before. A click presses the control through UI Automation or goes to its place in that window. Text goes only into a numbered text box that already has the focus. The real mouse and keyboard are not used, except in Background mode after a [question of its own](#a-step-that-takes-over). |
| Input in front | By number, or by keys for what has the focus. |
| The warning | The name of the control decides about it besides the title of the step. The question shows the name and the place. |
| The questions | The first one and that of each read say that names, values and places go to the model. See [what is sent](privacy.md#text-of-a-window-for-models-without-pictures). |
| The check | Vayun proposes a new read after each input. If a background window then gives nothing, the task ends. |

A list goes with one request and is not kept. The record of a step names the control and its place, not its number.
Guide reads a list before each step it names. Checked plans and drags are not part of this.

- `VAYUN_LOCAL_VISUAL_AGENT=0`, `VAYUN_NATIVE_HANDOFF_VISUAL=0` and `VAYUN_HOSTED_PICTURES=0` keep the model to short
  captions, as before. In the background, where a caption is not enough, such a task does not start.
- `VAYUN_WINDOW_CONTROLS=1` gives the controls to such a model after all. It never replaces the pictures of a
  model that gets some. Any other value turns the lists off for every model, also the ones beside a picture.
- A hosted model that refuses a picture gets the controls from its next task on, until Vayun restarts. The first
  question of that task says so.

### Controls beside a picture

A model that takes pictures gets the same list with each picture, up to 6,000 characters, as one read of the bridge
gave both. [`planner/numbered.rs`](../src-tauri/src/native_agent/planner/numbered.rs) puts it into the request that has
the picture, with the places counted as that model counts points. `--picture-controls` in front of the kind of worker
turns it on, and Core sets it for every worker with pictures.

- The question of each read names the picture and the controls. One yes covers that read and nothing else.
- An input names a point of the picture or a number of its list. All rules for a number in the table above hold, also
  the warning by the control's name.
- In a covered window a number stands for a click or a scroll. Text still goes only into the box that has the focus.
- If the app reports no controls, or the read of them fails, the picture goes alone. Recognized text does not
  take their place.
- **Visible pixels only** and `VAYUN_WINDOW_CONTROLS=0` turn it off. A Guide reads the list but names no number.
  A Dry run reads nothing.

Wine has no UI Automation, so the tests run the real client and driver with a
[planted list](../src-tauri/src/desktop_driver/elements/planted.rs). No test types into a background window.

### Reading the current window

The isolated Windows [local visual Act](#local-visual-act-on-windows)
bar recognizes a small set of complete read-only requests in English,
Thai and Chinese, including “ช่วยสรุปหน้าต่างนี้หน่อย”. It runs only on a
fresh task without notes, a live listener, shared frames or previous
context. Handoff, Drive, Private, Classic and background tasks cannot
use this route.

The [two questions](../src-tauri/src/native_agent/session/current.rs)
share one expiration time. First confirm a local foreground identity
check. Then review the process and confirm the image and local model
request. The driver has a single read-only lease. The captured window
must match the pinned process, document, focus and geometry. A changed
target fails the read. Resuming after a pause requires a new selection.
The model receives one image and the task and can return only a final
answer. The [offline checks](../qa/windows-runtime/migration-10.md)
use synthetic pins and no live model.

### Experimental local image search

The new [read-only Windows query](local-model.md#read-only-search-in-the-native-windows-build)
has a separate two-confirmation session. A single `ForegroundRead` driver
verifies the foreground app and frame without negotiating global input.
This route excludes Handoff, Private, Classic, dictation, live sessions,
notes, recent context and edits. The result cannot be reused as a mouse
command. It works when the model's files are on the PC, and
`VAYUN_NATIVE_LOCATOR=0` turns it off.

With `VAYUN_NATIVE_LOCATOR=1`, the local Act [planner](../src-tauri/src/native_agent/planner/lookup.rs)
can propose one search on its first text-only turn. Core tags the eligible
local worker. A model cannot change that tag, supply a screenshot or add an
action. A separate prompt names the target before the capture prompt.
The worker drops the planner, keeps its original deadline and returns the
result to the person. An explicit `/locate` request remains local from the
start and is refused at MCP admission before the overlay can offer Retry.

An independent [continuation](../src-tauri/src/native_agent/session/locator/continuation.rs)
for longer local tasks holds the planner until the person approves
sharing a possible position. The estimate is included once, under the
same time and turn limits. Only a final answer or a read proposal for
that same application can follow it. Any later input needs a new approved
read and the normal action review. No watch or click uses this path.

`locate`, with the model's files alone, and `watch_and_click`, with its switch, are
[tools in the middle of a task](local-model.md#the-tools-in-the-middle-of-a-task-in-the-native-windows-build),
for the local visual bar and for a hosted model of the bar, also in Private mode and for a spoken task. The
[session](../src-tauri/src/native_agent/session/locator/tool.rs) asks the same questions as for the command,
keeps the planner and its clock waiting, and gives it the answer. A new
approved read follows. The [loop](../src-tauri/src/native_agent/area.rs) of the area mode holds no window code,
so each reason to end has a test with a scripted desktop.

The separate [watch option](local-model.md#repeated-clicks-in-the-native-windows-build)
binds a typed request or first-turn local proposal to one terminal task.
Three confirmations cover local processing, capture and bounded input.
The [worker](../src-tauri/src/native_agent/session/locator/watch.rs) reuses
one mouse-capable driver and one verified checkpoint for that task.
An [image reference](../native/vision/src/watch.rs) keeps the approved
control or region fixed. Each fresh proposal requires another unchanged
capture before a click. This route is off by default. In it a model has no
authority to increase limits, supply a region or continue after approval.

The native [implementation](../src-tauri/src/native_agent/locator.rs)
uses the pinned local files and does not import a backend or send the
frame to a provider. The [pointer](../native/vision/src/pointer.rs) and
[geometry](../native/vision/src/locator.rs) are also available to Rust
callers. Synthetic checks are separate from live model qualification.
No timing gate is claimed for this implementation.

### Phase 1 progress on Windows

Use the path taken by each task to judge progress. The Windows installer
no longer holds a Python source, an interpreter or an extension module.
The `07b38d43` package had 108 first-party Python sources and the last
[development build](../qa/windows-runtime/voice-unicode.md) with a bridge had 98.
[`qa/windows-python-modules.json`](../qa/windows-python-modules.json) keeps
that last list for the comparison tools and the installer's cleanup.

The [Windows packaging check](../qa/windows-runtime/agent-deps.md) of the
earlier package records the removal of the Milvus client, pandas and grpcio.

| Path in the development build | Current state |
|---|---|
| [MCP discovery](#native-mcp-is-the-default) | Rust by default. No Python worker needed to list tools. |
| [Foreground Drive](#windows-foreground-drive) and [Private Drive](#private-drive-on-windows) | Rust by default for eligible tasks including checked plans and visual decisions on foreground Drive. [Background reads](#windows-background-reads) have a separate opt-in. Background input and some policy and voice combinations still use Python. |
| [MCP Handoff](#windows-mcp-handoff) | Rust by default for eligible Demo and local text-only Dry, Act and Guide tasks. Visual and background planners are opt-in. [Cloud Handoff](#experimental-cloud-handoff) remains experimental. The `native-runtime` build runs all of them in Rust, also in Private mode, with realtime task models and in a background window. |
| [Local Dry run](#local-dry-run-on-windows) from the bar | Rust for eligible typed and dictated plans. [Typed Act and Guide](#local-text-on-windows) use captions by default. [Visual Act](#local-visual-act-on-windows) has a separate opt-in. Other general agent sessions still use Python. |
| [Local speech](#local-speech-on-windows) | Rust handles local audio, [interruption during playback](#speaking-during-a-reply-on-windows), [intent decisions and readback](#spoken-commands-on-windows) and [hourly spending](#voice-spending-on-windows). In the Windows native build Gemini, OpenAI, OpenRouter and Qwen also [control tasks](live-voice.md) without Python, and a task can [get ready](live-voice.md) before the sentence ends. |
| [Installer and distribution](#phase-1--remove-all-python) | The standard installer has no interpreter, extension or fallback, and an update removes the earlier ones ([details](privacy.md#windows-upgrades)). A clean Windows run is still required. |

### What still requires Python on Windows

The native MCP server can discover tools without Python. The task selected
after discovery determines which runtime is required. The Windows bridge
source count excludes the interpreter and third-party dependencies.

The standard installer no longer has that runtime. There, a request that no Rust route
accepts is refused with a reason. The first two rows below therefore name
what a build from source without `native-runtime` still sends to Python.

| Area | What still uses Python in a build without `native-runtime` |
|---|---|
| Agent, Drive and Handoff | [Task selection](../src-tauri/src/agent.rs) can still select a process for unsupported profiles and follow-ups. [Handoff](../src-tauri/src/app/handoff.rs) enables only a subset by default. The [general worker](../bridge/openskydive_bridge/__main__.py) still runs Jiuwen or Classic, including actions beyond the native preview. |
| Voice and live sessions | None in the package: [voice](#realtime-voice-and-task-planning-on-windows) runs in Rust there. A Cargo build without the feature still starts [live voice](../bridge/openskydive_bridge/live_voice.py) and [live planning](../bridge/openskydive_bridge/live_brain.py) in the worker, with the [Windows adapter](../bridge/windows/speech_detect.py) for its audio. |
| Diagnostics and distribution | None in the package. [Voice readiness](../src-tauri/src/voice_setup/packaged.rs) and [Doctor](../src-tauri/src/doctor/native.rs) check only native files there. The checks for Python components remain in the source for a Cargo build without the feature. |

### Why an MCP connection can still need the interpreter

[Core](../src-tauri/src/app.rs) can prepare a bridge at startup when no
deferral rule applies. At task time, [Agent::dispatch](../src-tauri/src/agent.rs)
selects the worker again. If no selector handles the request, the
process worker starts the Python bridge. These are two separate checks
when verifying a build without Python.

For local foreground Act, the [bar selector](../src-tauri/src/app/handoff.rs)
can pick the text worker without a visual opt-in. Only the visual worker
shares an approved image with the model. The [visual planner](../src-tauri/src/native_agent/planner/visual.rs)
can request a foreground read, propose one input or submit a checked
sequence for one window. The
[general agent](../bridge/openskydive_bridge/jiuwen_agent.py) offers
`run_plan` and conditional local tools. The bar now supports a
[checked subset](#checked-plans-on-the-windows-bar) of those plans.
The isolated candidate also supports a checked `region_change` on foreground
visual plans and the restricted background route below. Conditional local
tools now include an optional [single verified click](local-model.md#single-verified-click-in-the-native-windows-build).
A separate opt-in enables bounded repeated foreground clicks. Broader
background input and returning search results to a continuing planner
still require other paths.

Before switching that profile, check permission for every read and
input, freshness of the target, interruption between steps, per-task
policies and ownership of follow-ups. Test both startup and the first
actual task with the interpreter absent. Keep image sharing opt-in
and verify Handoff separately.

### Checking what remains

1. Verify the command **and** the worker. A working Rust MCP connection
   can still hand a task to the Python process. Check local Act and Guide,
   background input, scoped work, unsupported actions, task policies,
   local and hosted Handoff, voice, and follow-ups separately.
2. For Windows speech, compare transcripts and the timing of holds with
   the existing command and Silero models. Verify interruption and session
   cleanup. Move the remaining turn handling, queue ownership and
   realtime provider connections off Python. Verify the native locator
   against the original and complete the missing multi-step tools.
3. Retire the interpreter discovery and runtime checks only after replacing
   their work. Inspect all files, loaded libraries and child processes for
   each supported configuration on Windows without Python. Keep the
   [Phase 1 exit criteria](#phase-1--remove-all-python) separate from the
   [performance checks](#functional-checks-and-phase-benchmarks).

### Realtime voice and task planning on Windows

The isolated Windows library re-exports the independent `vayun-realtime` crate's
[realtime state machines](../native/realtime/src/lib.rs).
The [connection owners](../native/realtime/src/connection.rs) run setup,
check bounded text messages, process interruptions and account for reported
usage. A [Windows transport](../src-tauri/src/native_voice/transport.rs)
uses WinHTTP secure WebSockets with a bounded reader queue. At most three
connecting or active sockets, including readers awaiting shutdown, can
hold a slot. A slow synchronous Windows call may outlive cancellation.
Each worker checks cancellation again before using a result.

- A typed foreground Act, Guide or Dry run task can use the saved Qwen Omni task model
  with pause on input enabled. Leave the visual override unset. An MCP task in any of these modes and an Act task
  in a background window can use it too. No demo, voice, early start or Private mode
  can select this worker. Only after local approval does the planner resolve
  DashScope credentials and use the workspace in `DASHSCOPE_REGION` and
  `DASHSCOPE_WORKSPACE_ID`. It sends text and the pictures you approve, and starts a fresh connection
  for each proposal so the history stays within the shared
  [planner limits](../src-tauri/src/native_agent/planner/limits.rs).
  This uses the ordinary JSON action parser, read checks, input monitor
  and separate per-action approval. There are no provider tools.
  The app shares one reported-usage budget across Qwen and Gemini Live tasks until exit
  (`VAYUN_BRAIN_CAP_USD`, default USD 3). An in-flight reply can overshoot
  that limit, and an interrupted reply may lack a usage report. A Gemini Live reply
  without a report counts as USD 0.05.
- **Streaming** takes the same typed requests through [Gemini Live](../src-tauri/src/native_agent/planner/realtime/gemini.rs)
  when no voice is on. That model replies with speech only. So it returns its JSON as the argument of one declared
  function, which runs nothing, and speech without that call is refused. This wire has run against prepared
  messages only, never against Google. Each proposal opens a session of its own. The one session for voice and actions
  that the bridge had is left out on purpose.
- `VAYUN_BRAIN=qwen4-local` (`chat_wire.py`) has no Rust route of its own. The app sets that variable itself, from
  Settings, and never to this value, so only a bridge started by hand can use it. Its job, a model on this PC that sees
  the window, is that of the [local visual planner](#local-visual-act-on-windows), with Ollama or
  LM Studio. A custom server on this PC gets the text planner until custom servers can take pictures.

- [Voice](../native/realtime/src/voice.rs) handles
  manual speech turns, 16 to 24 kHz conversion, one optional picture
  per utterance, interruption, transcript ordering and timeout events.
  The speaker's transcript and a tool's proposed intent remain separate.
  The caller must decline ungrounded commands, including a call released
  after the transcript deadline. A proposed answer cannot authorize a card.
- [Planning](../native/realtime/src/brain.rs) assembles
  text, pictures and tool results and collects a whole reply with usage.
  The Qwen path follows the existing task wire. The OpenAI text path is
  experimental and has no Settings entry. Replies require a matching
  response identifier and usable token counts. Missing or unparseable
  usage closes the conversation. Prices are snapshots from the compatibility
  worker. The caller must apply the same budget throughout the task.
- After a completed task the same bar worker can accept one typed
  follow-up in foreground Act. It verifies a digest of its last completed
  request, summary, task ID, provider and model. Context transfer needs
  fresh approval. This applies to the native hosted text bar and Qwen
  Omni. It never admits MCP origin or interrupted tasks. Another worker can
  only take over what the last bar worker recorded, for example after a change
  of model. It asks first and names the model that had the conversation.
  Core still refuses such a change until it asks `conversation::remembers`.
- The [offline transport checks](../qa/windows-runtime/migration-11.md)
  use synthetic frames. Live interoperability is unverified. OpenAI voice
  has an explicit library constructor that checks consent and budget before
  credential resolution.
- The [native Windows voice worker](../src-tauri/src/native_voice/cloud.rs)
  links Gemini Live, OpenAI Realtime, OpenRouter and Qwen to the existing Duplex microphone and
  speaker. The [voice session core](../native/voice-session/src/lib.rs) decides what each sentence
  does, the same for every provider and without threads, a clock or a device. The worker beside it
  owns those, one thread for each connection. The core holds, resumes and stops a
  task through [its side of the task](../src-tauri/src/native_voice/desk.rs). A new request, a change
  or a yes goes to the overlay's page, which does what its own buttons do.
  DashScope receives 16 kHz input and returns 24 kHz audio.
  Its workspace is pinned across reconnects.
  It uses Silero for speech boundaries, X-ASR for short commands and the shared hourly spending
  ledger. The worker sits in a slot of its own beside the task worker, so a
  conversation outlives a task. Only the personal bar can turn it on, while no task runs. For OpenRouter, the same committed
  sentence goes to a second fixed endpoint for transcription. The
  relay and transcription both select only OpenAI. Pictures and spoken
  approvals each need their own choice on the page and in the saved settings. The task planner is
  outside this worker. With early start on, a task [waits ready](../src-tauri/src/native_agent/session/sentence.rs) for the
  end of its sentence, and its model gets nothing before. All of this ran against scripted services only.
  See [privacy](privacy.md#native-windows-development-package)
  for consent, data transmission and costs.

### Local speech on Windows

The packaged [Rust speech library](../native/speech/src/lib.rs) accepts
16 kHz mono PCM16 and tracks 20 ms blocks across arbitrarily split
chunks up to 1 MiB per call. It keeps the 300 ms preroll, two-block
onset and default 500 ms quiet interval. The recognizer keeps the
500 ms leading silence and 480 ms tail for short commands.

The DLL opens the [Sherpa 2.0.4 C API](https://github.com/k2-fsa/sherpa-onnx/blob/v2.0.4/sherpa-onnx/c-api/c-api.h)
and ONNX Runtime directly after checking file sizes and SHA-256. These
are external native dependencies. The standard package still uses a Python
session and four Windows adapters. The native build has neither, and the
speech library is part of the app. Constructing an inactive voice session
does not load the speech DLL. The floor and energy detectors create
their listeners on first feed. Model-backed detectors still check
readiness before activation. A checkout keeps the Python package for
development and other platforms.

The build uses the wheel for its pinned libraries. It first checks the
checkout and then [stages both DLLs](../scripts/prepare_windows_speech.py)
in `bridge/windows-speech/lib`, outside the embedded interpreter. A
[separate resource map](../src-tauri/tauri.speech-libs-win.conf.json)
ships the libraries only in full Windows packages. The Python adapter
passes the native path to Rust. Setup and Doctor use a [shared file
check](../src-tauri/src/speech_resources.rs) and still verify the live
session dependencies. An older wheel cannot substitute for a missing DLL.
See the [layout comparison](../qa/windows-runtime/speech-layout.md)
and [offline voice checks](../qa/windows-runtime/speech.md) for measured
paths and missing real-model evidence.

### Voice spending on Windows

The [Rust ledger](../native/speech/src/budget.rs) handles the rolling
hour, last charge, reservations and compaction for the Windows build.
The `native-runtime` app links the speech crate and calls it directly.
The [session](../bridge/openskydive_bridge/live_voice.py) still obtains
the provider's usage and applies the configured limit. It reads both
the total and the previous cost in one snapshot before a new turn.
The adapter creates an opaque handle on first use. It serializes calls
and closes the handle on release. Independent handles lock the same
file during read, reservation and write.

The [checkout ledger](../bridge/openskydive_bridge/voice_ledger.py)
stays outside Windows packages. Both implementations use the same
three numeric fields. The [offline comparison](../qa/windows-runtime/voice-budget.md)
covers injected timestamps, charges and limits. Testing with real
provider usage and checking a clean installation remain open.

### Spoken commands on Windows

The Windows session sends intent tags, speech transcripts, evidence,
the local hearing and pause and question state to the [Rust table](../native/speech/src/policy.rs).
The result is an action and a reason. The session checks the question
owner and task again before acting. An echo cannot grant permission,
a quiet answer cannot allow an action and a stop during an unpaused
task only pauses it. A spoken resume cannot undo a pause button.

Rust also checks [numbers](../native/speech/src/numbers.rs), keeps
account zeros, handles [unfinished spoken scales](../native/speech/src/uppercase.rs)
and compares the local and remote hearings. The [Windows bridge](../bridge/windows/voice_numbers.py)
passes the original spoken fields to the speech library. Rust applies
[Unicode 15 NFKC and full case folding](../native/speech/src/normalize.rs)
in that order for comparisons. Intent names and answer codes keep their
exact spelling. See the [comparison results](../qa/windows-runtime/voice-unicode.md).
Rust handles
[Chinese script comparisons](../native/speech/src/t2s.rs) without a Python
callback. The four conversion tables come from the pinned OpenCC 1.4.2
dictionaries. Windows build checks reject the old wheel. See the
[comparison and package checks](../qa/windows-runtime/voice-t2s.md).
The [second adapter](../bridge/windows/voice_decide.py) preserves the
session's argument and result types. Neither adapter executes the result.
The two older Python implementations stay in the development checkout.

The [offline comparison](../qa/windows-runtime/voice-policy.md) checks
the decision table and text handling independently of model accuracy.
On Windows, [early-start decisions](../qa/windows-runtime/early-voice.md)
also use Rust. One query checks the partial utterance for short holds
and counts meaningful words. If the library is unavailable or text is
invalid, the session waits. This decision grants no permission.
Live session orchestration, transcript collection, provider events,
hold lifetimes and executing a confirmed request still require Python.

### Speaking during a reply on Windows

The [Rust playback controller](../native/speech/src/overlap.rs) tracks
queued speech for each session, lowers the volume while the person starts
speaking and checks whether to interrupt playback. It checks the most
recent microphone block and decides whether a short command stays
local. These decisions cannot grant consent, release the hands or start
a task. The live session still owns playback, permission checks and
provider events.

The Windows speech adapter borrows the caller's buffers for one call.
Creating an idle session does not load the library. Windows builds omit
`voice_overlap.py`. The checkout keeps it for other platforms and the
[offline comparison](../qa/windows-runtime/voice-playback.md).

### Standalone Windows driver

The desktop driver is a mode of `vayun.exe`. The app starts its own executable a
second time and speaks protocol 6 with it over a pipe. No separate driver file, manifest or interpreter is looked up
at run time, so a damaged or swapped file beside the app cannot select another driver.

Earlier packages held a C# driver of six files in `bridge/windows-driver`,
taken from the pinned SDK wheel. The [offline measurements](../qa/windows-runtime/driver-split.md) of that package
cover the driver protocol, including an isolated run without the runtime tree. An update removes
[those files](privacy.md#windows-upgrades). The build refuses a managed (.NET) image and the old
driver's names.

### Windows portable Demo

The [standalone preview](building.md#windows-demo-preview) has a separate entry point and
a restricted Tauri command table. Its in-process Rust worker simulates the same export.
No Python, desktop driver or model is needed in this folder. A separate
[worker comparison](../qa/windows-runtime/portable.md) covers the first request and
two warm tasks on the same test host. It does not qualify the full desktop installer.

### Windows setup and scripted tasks

On Windows, the [Private mode app chooser](../src-tauri/src/running_apps/windows.rs)
uses a dedicated protocol 6 session with input disabled. The driver returns
the application directory. Only running names reach Settings, in the original
order. The Windows picker validates its protocol reply directly, retaining
no window metadata after parsing. A request in progress or a repeat within five seconds cannot start
another driver. A separate [one-app Drive worker](#private-drive-on-windows)
checks the selected name when admitting each operation.

Eligible overlay Demo tasks and follow-ups use a keyless Rust worker even
with MCP off. They keep a roughly one-second delay per simulated operation and the
live confirmation setting. Pausing, changing settings or stopping a task
interrupts the timer. The separate MCP Handoff Demo retains its own timing.
The scripted Demo selector cannot start a real local or hosted planner.

Background input for a real driver and early start for live speech are
inactive in a silent Windows Demo. If either preference was saved, the
app now uses a temporary worker profile for startup, the bar, Demo Drive
and Demo Handoff. It keeps both preferences on disk. This applies to a
Demo model or explicit fake mode, with no private scope, task policy,
microphone, voice approvals, live voice session or realtime brain.
A request for background execution, early execution or steering still
fails the timed script selector. The newly admitted Handoff profiles use
the timed script with its own prompts. Existing immediate Handoff profiles
retain their original timing. See the [worker comparison](../qa/windows-runtime/saved-demo.md).

The [Windows speech setup](../src-tauri/src/voice_setup/packaged.rs) now
checks the worker's paths and dependencies in Rust. The Download button
streams the existing pinned assets, checks size and SHA-256, and extracts
bounded regular files into a temporary folder. See [cache handling](privacy.md#windows-setup-and-local-previews).
A Windows checkout with a `.venv` now checks the interpreter path and
standard package directories there. Even a broken virtual environment
takes precedence over the bundle. This is a metadata check, not an
import test. Other platforms retain the original setup. The Windows native build
asks for the same two models for Cloud voice, local dictation and pause words.

In the Windows package, Rust checks the task provider and model, compares
the installed provider list with the embedded list and handles an explicit
`--ping`. By default a [keyless helper](../bridge/openskydive_bridge/runtime_probe.py)
still imports the required Python packages, checks the actual symbols and
checks the native helper. Missing files, an unsuccessful exit, a timeout or
the wrong reply scope cannot establish successful imports. The full check
skips the ping on runtime failure. This diagnostic never tests Cloud Handoff.

Set `VAYUN_NATIVE_DOCTOR=1` on packaged Windows x64 for the faster file
and driver manifest inspection. The report marks imports as unverified.
See the [offline probe measurements](../qa/windows-runtime/diagnostics.md).

In an unmodified x64 package the Settings status check also recognizes
explicit torch, MLX and classic selections without importing the interpreter.
With Classic, even an unrecognized backend has the same inactive-agent
explanation on an intact stock package. Settings never prints that value.
An optional backend, modified search roots, an unknown choice or missing
package files use local capability discovery without walking unrelated
agent packages. This abbreviated Settings check cannot establish that the
full runtime works.

Windows omits the two setup modules `running_apps.py` and `voice_models.py`,
the legacy `doctor.py`, Linux X11, shell checks and RapidOCR support
(`x11.py`, `shell_ui.py`, `screen_text.py`), macOS TextEdit save verification
(`textedit_save.py`) and the Apple silicon MLX backend (`gui_actor_mlx.py`)
from the [package resource map](../src-tauri/tauri.windows.conf.json), portable
preview and upgrade directory. The Windows build checks every staged
module against the expected list. The earlier [101-module package comparison](../qa/windows-runtime/iris-package.md)
covers the Windows payload and two isolated Demo runs per desktop.
The checkout retains the reference
implementations for other systems, Python development environments and
offline comparisons. Fresh Windows runtime builds also omit CPython test
extensions and NumPy and Sherpa ONNX linker libraries. The Windows
[unpacked comparison](../qa/windows-runtime/picker.md) lists the size of
the executable separately from its dependencies. Keep an installed runtime separate from a development
`.venv`. See [measurements and checks](../qa/windows-runtime/drive.md).

### Windows pixel checks in the packaged agent

The Windows release now builds [vayun-vision](../native/vision/) as
both a Rust library and a DLL for the remaining task worker. Its safe
Rust functions operate on RGB buffers without knowing about a desktop
or interpreter. A separate [adapter](../bridge/windows/pixels.py) takes
the place of the checkout's pixel implementation in the Windows package.
The Windows manifest lists 98 Python modules. It omits `appearance.py`,
`color_block.py` and `region_guard.py`. It maps the Windows
[control adapter](../bridge/windows/same_control.py) to `same_control.py`
and uses `pixel_types.py` for shared value types, decoding and recognition
coordinates. A checkout and other platforms retain the Pillow implementations.

The package's `pixel_check` uses Rust to count and bound differences.
The `watch_and_click` tool uses it for control shape, tone and the
agreed block's colour, geometry, uniqueness and overlap with text.
It also compares the control's position, label, row and window context,
joins changed blocks within or around the agreed area, and flags new text.
Recognition, decoding, orchestration, input monitoring, consent and click
dispatch remain separate. Windows packaging checks both adapters, the
shared value types and the versioned library. See the
[pixel comparison](../qa/windows-runtime/vision-library.md) and
[control and area comparison](../qa/windows-runtime/region-checks.md).
The [portable demo](#windows-portable-demo) does not need this library.

### Private Drive on Windows

With native foreground Drive enabled, a configured non-Demo model and
MCP enabled, a private task uses the one-app Rust worker when manual
input pausing is on and background input, microphone, automatic voice,
voice approvals, early start and external policy are off. The worker has
no provider settings or child interpreter. Handoff and the overlay have
separate routing. The global `VAYUN_NATIVE_DRIVE=0` rollback still applies.

Only a named, parsed operation on the exact selected app can reach a
local approval. If the app is behind other windows or closed, further
questions can bring it forward or open it. No other app is named. A read must pass a unique, complete title query and
exact running display-name check in addition to the normal foreground
and surface checks. A write must match the previous read and pass the
existing focus, geometry and pixel checks. Unscoped operations and the
`list_windows` probe are refused. A plan requiring that probe cannot
complete under this policy. There is no retry in a different backend.

The isolated build also takes this task with **Background input** on. It then starts the
[background Drive worker](#directed-background-input-on-windows) with [the one picked app](#one-picked-app-for-every-worker).

See [privacy and revocation](privacy.md#private-drive-on-windows) and
the [offline denial benchmark](../qa/windows-runtime/private-drive.md).
The comparison cannot certify live capture or input on real applications.

### Windows Dictation

When the selected voice is Dictation and the microphone is on, the WebView
supplies text to eligible foreground Drive and scripted Demo tasks. They can
use Rust directly. The worker gets no audio device, and an active or pending
Cloud voice request keeps its original route. The same restrictions apply to
Private mode, policy, early start and background input. Real Handoff planner
selection is unchanged. The [earlier comparisons](../qa/windows-runtime/dictation.md)
measure Demo and Drive only.

The [single suggestion preview](#local-preview-from-the-windows-overlay) can take text from Dictation. Pause on input
must be on, voice approvals off, and no live voice session requested or
active. The caption-only path is limited to Dry run or Guide. The
[visual Act experiment](#local-visual-act-on-windows) has a separate
opt-in. To submit a completed transcript there, both the selected and
requested modes must be Act. Each route can handle a follow-up on the
same task and worker after explicit mode selection. The saved microphone
setting never changes. The bar's workers for a hosted or custom model take such a
transcript in Act, Guide and Dry run under the same rules. MCP tasks still need the
microphone off. With MCP off, an eligible profile can skip the
Python preload for its own mode.

### Local Dry run on Windows

With the default native Windows build, an eligible **Dry run**
from the bar now uses a [Rust planner](../src-tauri/src/native_agent/planner/dry.rs)
without starting Python for that turn. Select the built-in Ollama or
LM Studio profile with a local model, pause on input on and voice
approvals off. Leave the microphone off or use [Dictation](#windows-dictation)
with no pending or active live voice connection. Only the completed
transcript can reach the planner, after approval. The saved and requested
modes must both be Dry run for this transcript path. Leave background input, private scope, live
voice, early start, realtime brain, external policy and worker overrides
off. MCP can be on or off. Other profiles retain their original routing.

The bar names the model and asks before sharing text on loopback.
As in the Python bridge, the model may look first. It can propose one read of one
app, or Vayun does if the request names one running app, and that look has a question of its own. After a no, or
if the window has nothing to read, the plan is made from the request alone, and the summary says so. One yes to the
model covers up to 3 requests, which return a text answer or a proposed sequence
of 1 to 16 steps. The worker validates every step before it shows any. At the bar a step
shows the app, the kind and the model's title in quotes, or what it would type if it has no title. An MCP client
and a task in Private mode get the title alone, or a fixed one. Titles are one line of at most 160 characters. The
worker cannot send input, and it discards the proposed coordinates. A preview
does not establish that the task succeeded.

A correction can interrupt the request before the first step is shown.
Resuming or revising it requires fresh consent, and a look is asked about again. Only requests issued count
toward the original limit of 40 calls. See the
[offline comparison](../qa/windows-runtime/dry-plan.md) for the
isolated session and the checks still needed before installation.

Leave `VAYUN_LOCAL_PREVIEW` unset for this default. Set it to `0` to
disable this planner or `1` to select the existing single suggestion
preview for Dry run and Guide. These switches act on the desktop process.

### Local text on Windows

In a Windows development build with `native-drive`, the bar can skip
Python startup for typed Act and Guide. The requested foreground mode
must match the saved mode. Use a built-in local Ollama or LM Studio
model with pause on input enabled. Turn off voice, microphone, voice
approvals, early start, Private mode, background input and Realtime.
Leave the native worker and policy switches unset. Setting
`VAYUN_LOCAL_PREVIEW=0` opts out of the default text selection. An
explicit `VAYUN_LOCAL_VISUAL_AGENT` keeps its own Act selection.

The worker asks before sharing the task. It sends short captions to
the model after approved reads. It cannot verify a visible button from
its caption. In the isolated build it sends [the controls of the window](#work-without-pictures) instead. Act can request individual inputs with separate approvals.
Guide names one step at a time without sending input. The
[single suggestion preview](#local-preview-from-the-windows-overlay)
is still available separately. A typed follow-up must select the same
foreground mode again on the same task, worker and model. Changing
the provider or revoking access requires a fresh start. Other profiles
may still require the compatibility worker.

### Local preview from the Windows overlay

Set `VAYUN_LOCAL_PREVIEW=1` on the desktop process to try the Rust
planner on a Dry run or Guide request. This is independent of
enabling MCP. Choose the built-in Ollama or LM Studio provider,
a foreground profile with the microphone
off or [Dictation](#windows-dictation) as described above. Exclude active
voice, realtime brain, early start, Private mode and external policy. The
same native build and rollback switches as scripted overlay tasks apply.
The native planner accepts up to 16 KiB of plain text in UTF-8. The bar says so
before it sends a longer one, and keeps the words.

The worker requests consent before the first provider call and each
read. It can reason about short window captions. It ends at the first
suggested input. This is a single preview without interactive Guide
steps. See [changing instructions](#changing-a-local-instruction). It does not change the Act workflow or enable hosted
planning. Ineligible requests keep their regular routes at admission.
The command cannot set the opt-in, select a different address, or transfer
an active task between engines. Unset the variable to restore normal routing.

### Local visual Act on Windows

In the isolated build this path is the [normal one](#choosing-a-worker-in-the-isolated-build)
for a local model that accepts images. In the default build set
`VAYUN_LOCAL_VISUAL_AGENT=1` **on the desktop process** to opt
into an experimental in-process Rust path. Use a vision-capable model
from the built-in Ollama or LM Studio profile. Start a fresh **Act**
task from the bar with pause on input enabled and voice approvals off. Leave the microphone off or
use a completed [Dictation](#windows-dictation) transcript. A pending or
active voice session is excluded. The worker receives transcribed text
without audio. See [eligible app notes](#app-notes-on-the-windows-bar).
Use the standard Windows build with
native Drive enabled, without a task policy, backend override, early
start, Private mode or background input. Leave the Handoff rollback
switch unset. The option does not require MCP.

Read the [privacy notes](privacy.md#windows-setup-and-local-previews)
before enabling it. Check for the named local model and the 40-request
limit in the first prompt. Each approved image request adds one PNG to
one local request, up to 1,280 pixels per side and 6 MiB encoded.
The 12 recent steps keep captions and action data. Immediately after
each successful input Rust proposes another read of the same app.
The user still decides whether to share a new image. The proposal needs
no model round trip and takes none of the 40 requests. A refused,
cancelled or incomplete read cannot stand in for verification. For individual proposals the model
must inspect the new image before continuing or declaring success.
[Checked plans](#checked-plans-on-the-windows-bar) verify intermediate
steps locally and require a new image before returning to the model.

In addition to clicks and focused keys or text, a local visual model can
suggest a scroll or drag. Both require a named app and a current approved
image for that proposal. The worker checks the image dimensions, scroll
direction and page count or both drag endpoints. It presents the exact
action before dispatch. A planner without pictures rejects these gestures.
The existing driver checks foreground identity, pixels and focus again
before dispatch. An interruption revokes pending work. The planner
allows 90 seconds per call within 15 minutes of work. A question that waits
for you does not use that time.

For a subsequent turn see [local follow-ups](#local-overlay-follow-ups).
Ineligible profiles and starts with extra context keep their normal
handlers, which can use Python. Refusal or failure after
native admission ends the task without replay. This option is separate
from Dry run, Guide, MCP Drive and either Handoff planner. Unset the
variable and restart to disable it. The [offline comparison](../qa/windows-runtime/visual-agent.md)
covers request construction only. Keep this path experimental pending
live consent, focus and model checks and full application measurements.

### Checked plans on the Windows bar

With local visual Act enabled, the Windows bar can accept a
`run_plan` proposal from the local model after an approved image.
The plan must name the same app. It can include click, double-click,
type, key, scroll and wait proposals. Every step needs a title and a
check for a changed image or newly visible text. All input targets
must have exact, unique labels that are already visible. The desktop rejects ambiguous
labels, arbitrary code, coordinates, supplied element numbers and
unverified actions. In the isolated build a hosted model of the bar and a local
visual Handoff can propose such a plan too. Text-only, background and preview workers cannot.

1. The user decides whether to allow a separate local OCR read.
   The foreground window identifier and image digest must still match
   the image the model saw. Vayun binds each label to a unique line.
2. Each proposed input goes through the ordinary approval, freshness,
   target and hands-off checks. The driver verifies window identity
   and pixels again at dispatch. Keyboard input requires existing focus.
3. A `wait` takes `seconds` greater than zero and at most ten. It has no
   target and sends no input. The worker continues to receive controls
   and check for manual input. It does no screen polling during the delay.
   When the time elapses, it offers one new local verification read.
4. After either an input or a wait, the local read requires a new
   approval and must verify the expected change. Remaining labels must still match their original
   lines. Any mismatch ends the attempt without a retry.
5. After the final check, the local model needs a separately approved
   image to continue. A pause or an edit discards pending proposals.
   Resume starts with a fresh image request.

The limit of 40 turns includes the proposals of a plan. A plan has up to seven
steps. Each takes two turns, one for the input or wait and one for its
check, so near the end of the limit a plan has to be shorter. Each wait
uses the same budget as an input, keeps the original task deadline
and loses its timer on interruption. The
[synthetic comparison](../qa/windows-runtime/bar-plan.md) describes
the additional prompts and the limits of these measurements.

### First look and a restarted app

The native task planners of the Windows build port `first_look.py` and part of `restart.py`.
A [matcher](../src-tauri/src/native_agent/planner/first_look.rs) compares the request with the display
names of running apps, from a short-lived driver session without input that has 5 seconds.
One named app gives a proposed read before the first model request, through the ordinary approval. It counts
as one of the task's 40 turns, and in a Guide as the first of the looks its question names. The driver reports other names of an app and its number
of windows too, but this list has display names only. So a second name of an app is not matched, and an app
without a window can be proposed. The read then fails as a model's own would. When the local
[search of a window](#local-visual-act-on-windows) is offered, that comes first and there is no first look.

A native read looks the app up again each time, so a restarted app needs no refresh. A read that finds
its window gone, after an earlier read worked, tells the model so and lets it ask again.
Private and Background tasks end there, as they did. A Guide waits with the step on screen until the app is in front
again.

### Response language on the Windows bar

Both local experiments accept Automatic or a language selected in Settings.
The [Core](../src-tauri/src/language.rs) owns the language. A matching
local request uses a [worker bound to that choice](../src-tauri/src/native_agent/reply.rs).
The worker checks the tag again before asking to use the model.
It uses a fixed instruction naming the language for the final answer.
On Automatic, and for MCP tasks, every planner reads the [script of the request](../src-tauri/src/native_agent/planner/language.rs)
by the rules of `request_language.py` and picks from the same fixed list.
Model identifiers, JSON keys, app names, quoted input and recap data remain
unchanged. The model can still answer incorrectly.

The existing switches, local model checks, private and background exclusions,
voice restrictions and per-step approvals still apply. The two opt-ins
remain independent. The setting cannot turn on visual Act, select a
provider or authorize input. It adds no language preference to MCP requests.
See the [Thai follow-up measurements](../qa/windows-runtime/reply-language.md)
for the isolated session comparison and limitations.

### App notes on the Windows bar

The workers of the bar, with a local, hosted or custom model, use the
[app notes selector](../src-tauri/src/native_agent/app_notes.rs).
Core supplies the notes from local storage and the name of the app that
was in front. The page cannot supply either. The app in front and
apps named in the current request qualify. In Private mode only the notes of
the picked app do, whatever the request names, as in
[`OneApp.notes_for`](../bridge/openskydive_bridge/scope.py). A Background task follows the first
rule. A prior request, summary or image cannot select an app. A revision replaces the old
selection even when the new set is empty.

The Windows path compares names in any script without regard to case. It
checks the immediate character on each
side of the name with Python 3.12 word boundary rules. It does not infer
word breaks within a sentence or normalize a name. A letter that only looks
like an ASCII one, such as a dotless i, does not match it. A damaged entry
makes the request ineligible. The limits of Settings bound the size. The app in
front of a Store window has no name here, so its notes need the name in the request.
A new ineligible task keeps its existing route.
A live native worker cannot switch to Python to accept a revision.

A nonempty selection requires full-panel review. Rust names the local
destination and counts the notes without displaying the note text in
the event. It rechecks the original selection against the saved settings
before each call. If permission is gone or any selected app's notes
changed, it drops the whole selection. The ordinary approval and input
checks still apply. [Offline comparison](../qa/windows-runtime/notes.md).

### Changing a local instruction

The Windows bar can revise an active Dry run, Guide or Act task on its own
worker at any moment, also with a cloud model, in one background window
or in the selected Private app. It can revise an MCP Handoff the same way.
Such a task is then yours: its questions stay on this computer, and the MCP
client learns only where the task stands. A change that comes while the model works
cuts that request. The request still counts, and its answer is dropped. An
accepted correction replaces the pending prompt and clears the last
observation. If paused, the task stays paused. Review the new question in
the panel: it shows the change in full and names the model, the destination,
any recap and the recent actions. After you allow it, a visual or text Act
needs a separately approved fresh window read before the next step. Old
answers cannot approve it.

The original request plus up to eight corrections must fit in 16 KiB of
UTF-8. A prior recap is counted apart. A running planner keeps its original
deadline, remaining calls and action history. The bar reports the change
as read only after a successful model reply. A late or unsupported
change cannot start another worker. An MCP client cannot send one.

These tasks go on as they were, and the bar says the change was not taken:
Drive, whose next step another agent decides; Classic and the Demo, with a
fixed set of steps; and an image search with `/locate`, whose approval covers
one look with the words it named. A task policy takes a typed change, and asks
before the model gets it. A conversation cannot change such a task.

### Pause on input switched off

A native worker takes `--no-pause-on-input` right after `--native-agent`.
Anywhere else, or twice, it is an unknown argument. The marker changes no
other permission of a worker. With it, using the mouse or keyboard does not
pause a task. A step for the window in front still compares the desktop's
input counter just before its input is sent, and an input at that moment
holds the step back. A step for a covered window looks at
[that window](#a-task-beside-the-person) instead.
Live frames of a window are only offered while a touch can stop them.
Changing the switch, or another approval switch, during a bar or Handoff
task drops its open question and waits for Resume. In Drive only the open
step is dropped. Pause, Stop and Esc do not depend on the switch.

### After the press that lets a task go on

The press that starts a task, answers its question or resumes it is no touch,
and neither is what the hand does right after it: the release of the button
and the pointer moving off it. The times are those of the bridge. Within two
seconds of the press, input counts as part of it if no more than half a second
lies between one and the next. A press on its own after a gap pauses the task.
After a spoken resume nothing is forgiven.

No input of a step goes out while that hand still moves, and no open window
is brought forward, where the person's own keys would then land. The worker
waits until the last input is 400 ms old and compares with that state from
then on, as exactly as before. A hand that does not rest within the two
seconds pauses the task. A look at a window may go on while the hand moves.

With a [conversation](live-voice.md) that controls the task, the same holds for what you say. If you begin to
speak after your yes and before the input, the step does not run. Once you have finished, the task looks at the
window again and asks again. The worker checks this when the hand rests, and once more right before the first input
of the step. A run of clicks checks it before each click and goes on after you have finished.

### A task beside the person

A task that starts in Background mode, or a follow-up in it, is not paused by
the person's mouse or keyboard. Act with **Send input directly to controls**
uses the same worker and keeps the pause, and so does every task over MCP.

The input counter of the desktop says nothing about a window while the person
works in another one. Before the first event of a step the worker looks at the
window instead: the same window and program, in its place, covered as before,
with the picture of the approved read and the same focus inside it. If the
person holds a mouse button over it, brought it forward, or changed its focus
or picture, nothing is sent. The task reads the window again and asks for the
step again. After four such refusals it ends and gives the reason. An edit
that never began does not count towards the edits of the task. One that ran
does, also if the look at its effect fails.

The driver works as before and reports the person's own activity in its
receipt. In such a task that part is accepted when the driver saw input of the
person. Input to the whole desktop, the window coming forward, or an unknown
end of the step still end the task.

Guide and Dry run send no input, so hands never pause them either, whoever
started them. A look at a window still needs that window in its place.

### A step that takes over

Some steps do not work in a covered window: a shortcut, Enter or Tab, a longer
text, a field without the focus. In Background mode the model may then ask to
take over the mouse and keyboard, right after a read of that window. The
question has the button **Take over**, as in Python, and says what a yes means.
The model's reason stands at its end, marked as its own words.

| Rule | How it is kept |
| --- | --- |
| Who may ask | A task that started in Background mode from the bar, or a follow-up in it. Core gives that worker `--may-take-over`. Never with **Send input directly to controls** or **Visible pixels only** on, in Act, for MCP or for a second app. In Private mode only for the picked app. |
| What the yes covers | The task's own window comes forward. Nothing is clicked or typed. |
| What follows | The window is read again, with a question. Each input has one too, also with the button **Take over**, and the checks of a window in front. |
| The person's hands | They pause the task as in Act during such a step and 1.5 seconds after it. Someone who uses the mouse or keyboard when it would begin goes first. |
| Another window in front | The yes for the window in front is void and nothing is sent. The task goes on in the background and reads the window again. |
| Giving the front back | At the end of the task, and at a pause by the button or by voice. Vayun asks Windows once and never forces it. It does nothing if the person went to another window, or if theirs is closed, minimized or hangs. |
| Left as it is | After a pause by the person's own hands, and after a stop in the middle of a step, whose input may still arrive. |

Between such steps the window stays in front, so that keys go where the last
click went. A follow-up after **Send input directly to controls** was switched
on needs a new task: the worker that finished the last one could take over.

### Local overlay follow-ups

After a local overlay task, the next typed request can stay in Rust.
The bar sends `set_mode` immediately before `follow_up`. It must be
the same task and the same running local worker, including response
language, model and provider. Eligible typed Act and Guide use the
[local text worker](#local-text-on-windows) by default. Sharing
images in Act requires the visual opt-in. The single-suggestion
Guide and Dry run previews share a separate opt-in. All need the built-in local profile, pause on manual
input enabled, voice approvals off and no active voice. An earlier
Handoff or Drive worker cannot supply the local follow-up.

Each turn asks again before using the previous request and summary.
The new goal holds up to 16 KiB of UTF-8, and the request and summary before
it up to 20 KiB together, counted apart.
The [worker's own record](../src-tauri/src/native_agent/conversation.rs)
adds the earlier turns of the conversation and the title and app of each
step that ran, up to eight turns, of which those before the last hold up to
6 KiB. It is used only when the task
ID, request and summary in the command match its last turn, so the page
cannot supply it. The question says when it goes along. The
prior turns are untrusted text. There is no
reused action, input permission, frame or target. A previous summary is
never a successful verification. The new planner starts with empty
action history and a fresh budget. An unsafe or malformed recap on
this route ends the request. The program never retries it in Python.

A request that was stopped, declined or failed is a turn like any other. Its
summary is `Stopped`, or the reason that the bar showed. After a stop the bar
gives the next request a new task ID, so nothing the stopped task still says can
reach it, and names the stopped one in `previous_task`. The
[Agent](../src-tauri/src/agent/go_on.rs) gives the conversation the new ID and
passes the name on to nobody. A change that the model had not read is no part of
the turn. If the worker of a task is lost, or a bar request gets no worker, for
example because no model can take it, the next request can go on from it too
once that is settled. The record of the
turn notes who had it: the question says nothing of a model that got no yes.

Without that name, another task ID, another profile or a changed worker that has no
such record blocks replay of the recap. Start a fresh request. Classic and an
image search with `/locate` have no follow-ups.
An instruction sent
while work is in progress is distinct from a subsequent request.
A missing or invalid mode after a local turn fails before routing.
If a mid-task instruction arrives late, the desktop reports it as not taken
without starting a new worker. A running voice bridge can still settle
its own pending spoken instruction. It cannot recall a text worker's turn. See the [offline measurements](../qa/windows-runtime/follow-up.md).

### Sensitive action warnings

The [Rust word checks](../src-tauri/src/native_agent/commitment.rs)
and [label checks](../src-tauri/src/native_agent/commitment/label.rs)
port two functions from `gate.py`. They can add a caution to the
existing single-use question before input. An explicit risk flag
from the plan can also trigger it. When Vayun shows the warning
locally, the full question must be reviewed before approval. Private
requests retain their local-only route. The existing client approval
setting still applies to ordinary Drive. A negative classification or
`risky=false` cannot suppress the question for a real native input.
The simulated worker follows the Demo settings described below.

For a numbered control, its own kind and name decide about the warning, as
[`element_labels.py`](../bridge/openskydive_bridge/element_labels.py) does. A
control without a name is judged by the names in it, and a text by the button it is on. A click by
coordinates looks up the controls at that point of the last read. The original name counts, also where a
key was taken out of the name that is shown.

For a numbered line of text, the label comes from a previously approved,
unambiguous OCR observation. A visual line has no known control role.
The visual check also reads the raw line so a label such as
`[Delete]` cannot disappear as presumed state metadata. Use the
generic visual role, which can flag prices on a row that a
more specific role would exclude. No second read is made
for this check. A warning can be wrong or absent. Neither a title nor
an OCR label can authorize input. The [comparison](../qa/windows-runtime/commitment.md)
covers synthetic text, independent of real capture and model latency.
The interpreter's remaining input, scope and selective approval paths
still need separate coverage.

### Timing logs on Windows

`VAYUN_RUN_LOGS` works in the native build as in the Python bridge. Set it to a folder before
Vayun starts, for example a user variable `VAYUN_RUN_LOGS` with the value `D:\vayun-runs`.
Each task of the bar, of Private mode, of a background window and each MCP `run_task` then
leaves one file there, named by its local start time. Without the variable, or with `off`, `0`,
`false` or `no`, nothing is written. With `VAYUN_TASK_POLICY` nothing is written either.

`uv run scripts/run-times.py FOLDER` prints a table of the latest tasks, for example:

```text
run                          result    preparing  model  driver  steps  total  model calls  plan steps
20261229-090000-4711-000003  answered       1.50   2.00    0.90   0.60   9.00            1           1
```

The [writer](../src-tauri/src/native_agent/run_log.rs) takes no text, only lengths and kinds:

| Line | What it holds |
|---|---|
| `task_received` | Length of the request, the model's name |
| `model_call_started`, `model_call_ended` | Number of the call, its time. Written when the call is over |
| `tool_call` | Kind of the step (`read`, `click`, `type`, `locate`, …), its time in the driver. `give_back`: your own window is brought to the front again after a step of a Background task that took it |
| `plan` | For each step of a checked plan: kind, time of the step, time of its check, length of typed text |
| `steered` | Length of a change that was taken |
| `paused`, `resumed` | Who did it: `pause_button`, `user_input`, `voice`, `voice_soft` or `resume_button` |
| `run_ended` | `answered`, `stopped` or `failed` |

Every step asks here, apart from the later looks of a guide. The time that a question, or a step of a guide, waits for
you is in `preparing` and `total`. Each look of a guide is a `read`, and so is the extra one that finds a named control.
Compare the columns `model` and `driver` with other runs. Token counts, generation IDs and the
events of cloud voice, which the bridge logs, are not in these files. Classic, `/locate`, Drive
and the Demo have no log. A log that cannot be written is given up, and the task goes on.

### Windows background reads

The desktop environment switch `VAYUN_NATIVE_BACKGROUND_READ=1`
selects a read-only experiment when Windows **Background input** is on.
It requires a real model profile, MCP, pause on input and a fresh silent
Drive. Leave Private mode, voice, voice approvals, early start, task
policies and worker overrides off. Without the switch the existing
background worker handles the task. This experiment is separate from
foreground-only pixel capture.

An approved `computer.app("Notes").read(view="image")` can capture one
window even when another app covers it. Use its exact display name.
Text reads list [the controls of the window](mcp.md#controls-and-recognized-text-on-windows) in the
native build and use Windows OCR otherwise. The application must have a single visible,
non-minimized window with a unique caption, a matching process and
verifiable geometry. The driver must agree on the binding before and
after capture. The worker rejects desktop reads, streaming,
input and plan window guards. It can list the names of running apps after
a question of its own. A denial or failure does not
switch to a foreground or Python worker mid-task. There is no image
reuse, decision-provider evidence or permission to act on the rows.
Changing background access in either direction revokes the active Drive.
Real window capture remains unverified. See the
[offline refusal measurement](../qa/windows-runtime/background-read.md).

### Private visual tasks and Classic on Windows

In the isolated Windows build, use a typed request with a saved
Ollama or LM Studio task model. For a Private task a hosted model works as well.

- For a Private task turn Private mode on and pick one app in Settings.
  The planner gets the saved name as data. Every read must match
  that exact foreground app. The driver binds the first observation to the
  Private selection before returning it. Each input needs a fresh
  observation, its own approval and a separately approved verification.
  Act shares approved pictures with a model that accepts images and the
  [controls as text](#work-without-pictures) with any other. Guide shares such a list for each step and sends no input. A hosted
  model that accepts images gets a picture in Guide too.
  Dry run looks at the picked app once at most. Changing the scope or an input
  setting retires the task. A change of the request in mid-task keeps the
  same app and asks again. A follow-up in the same mode asks before it shares the previous
  request and summary. The saved notes of the picked app go along, counted in
  the first question. No stream, batch or realtime model may enter
  this route. An MCP `run_task` gets a worker of its own for the same app. With a local
  model it shares the controls as text. It takes no follow-up. The one-image launcher policy remains
  separate and read-only. `VAYUN_PRIVATE_VISUAL_AGENT=0` turns Private Act off,
  also for MCP.
- With Private mode off, `VAYUN_AGENT=classic` selects a single-step
  foreground bar for fresh local Act, Guide and Dry requests. Act shares
  captions unless `VAYUN_LOCAL_VISUAL_AGENT=1` explicitly enables images.
  Background input and the other launcher variables must be off.
  Guide stops at a proposed input. Dry proposes text only. Each model
  turn has at most one desktop proposal. A correction ends the current
  task and needs a fresh request. This subset does not support automatic
  restart, recap, saved notes, Handoff, private selection or cloud models.
  Doctor checks model and launcher compatibility. It cannot establish
  which window is active or whether the user will approve an action.

### First look and Guide on the local Windows bar

A Private visual task can propose its first image read locally when
the request explicitly names the selected app. The match uses the
full case-sensitive display name and a small set of phrases. It never
enumerates other windows. Vayun first asks to use the selected model,
then asks separately to read the window. The proposed read consumes
one step even when no model call was needed to propose it. A miss uses
the usual model request. The image must still pass the Private checks.

A Guide goes on step by step, as with Python, with local, hosted and realtime models, from the bar and for an
MCP client. The model proposes a read, and after an approved look it answers with one step:

| Part of the answer | What Vayun does with it |
| --- | --- |
| `title` | Shows the model's own words after cleaning them: one line, at most 160 characters, no control or direction marks, keys taken out. The user's language applies as for any answer. |
| `x` and `y`, for a model with pictures | A point in the approved picture. It becomes a circle at that place of the main screen. |
| `element`, for a model with a list | A number of the latest list. The circle goes around that control or line. |
| `target`, for a model with captions only | A name. Vayun looks for exactly that name as one label of its own, once in the window, with one more picture that stays on this PC. |
| `kind` | Says whether one click finishes the step. Then a click in the circle counts as done. |

No answer of a Guide can become an input. A place outside the look, on another screen or in a window that has moved
since gives no circle, and the words stay. After **Next** or the click, Vayun waits a moment and looks at the same app
again, while it is in front. One yes covers up to 16 looks within five minutes, and the question says so. The
person's own mouse and keyboard neither pause the guide nor cut a look. Pause, a change of the request and another
app need a new yes. The requests count toward the usual 40, and the time at a step does not count toward the
task's. A step left alone for ten minutes ends the guide. An open menu cannot be looked at, so the
model names a menu and its entry in one step. A step has no known end, so the bar shows its number without a total.
A new task or follow-up needs fresh consent. Classic keeps its single suggestion.

### Directed background input on Windows

Only the isolated `native-runtime` build has this path. Turn on the saved
Windows background input preference and keep pause on input on. Gestures
and edits then belong to the normal background profile. Every one still
has its own question. Set one of these on the desktop process to `0` to
take that part out.

| Variable | What `0` removes |
| --- | --- |
| `VAYUN_NATIVE_BACKGROUND_INPUT` | All background input. MCP Drive keeps its reads. |
| `VAYUN_NATIVE_BACKGROUND_EDITOR` | Typing and editing keys for MCP Drive. |
| `VAYUN_NATIVE_BACKGROUND_GESTURES` | For the bar, everything but one left click. |
| `VAYUN_NATIVE_BACKGROUND_BAR_EDITOR` | Typing and editing keys for the bar. |
| `VAYUN_BACKGROUND_MULTI_EDIT` | The second and third edit in one bar task. |

Leave `VAYUN_NATIVE_BACKGROUND_READ` unset. Its explicit read-only or
disabled selection takes precedence.

- MCP requires a fresh silent Drive. Request an image of one named window,
  then request one left click, right click, double left click, anchored
  scroll or drag in that window. Scroll up, down, left or right by more
  than zero and at most ten pages. For a drag, both endpoints must lie
  in the approved image and map to different pixels. Only clicks and
  scrolls can target a numbered OCR label. A numbered control takes the same gestures, and a plain click on a
  named one is [handed to the app by Windows](../src-tauri/src/native_agent/desktop/driver/directed/control.rs)
  without any pointer message. A text-only read grants no
  raw pixel target. Double clicks and drags each use a single dispatch.
- For a typed task from the bar, select Background mode, or Act with the
  preference on. Use a task model that accepts images: a keyless local Ollama or LM Studio one, a
  hosted or custom one, Qwen Omni or Streaming. The model can propose an image read and a left click using
  that image. The worker pins window identity across the task. In Private mode it takes only a window of the
  picked app. There is no batch or remote start. The next request
  can continue the last one. It asks again, naming the previous request and
  summary, and starts with no picture, pinned window or used edit. The
  next step after input is a separate approval to verify by image.
  The planner can also propose a right or double click, scroll or
  drag within that image and the edits described below.

Each read and gesture needs separate approval. The client checks the
window, geometry, image digest, human input and fresh capture ID. It uses
Win32 to check which enabled client windows contain each endpoint, again
after inspection and just before the pipe write. All must have the same
owner process as the approved window. The checks exclude title bars,
disabled children, menus, WPF capture surfaces and ambiguous hits. This
independent check covers the minimum protocol 6 point response where
the driver reports enablement as unknown. A negative response stops
the operation.

Only a ready surface pointer on a connection with global input disabled
is eligible. A wheel or drag requires a single raw pointer offer. The
driver must acknowledge dispatch evidence v1 and report local dispatch
and complete cleanup with unchanged focus, cursor, window order,
clipboard, input activity and global input. A local position message
can accompany a gesture. The driver may place a temporary takeover
panel over the target of a drag. An uncertain or unreported side effect
ends the attempt. The pointer route has no keyboard input, activation,
held-drag session or global fallback. Protocol 6 keyboard requests can
prepare a different editor before sending input.

A window without a verified route takes no background input. Vayun says so,
sends nothing and keeps the Drive task. It never uses global input instead.

An approved image read can identify one focused Unicode Edit, RichEdit20W
or RichEdit50W child in the same process and thread. Some apps clear
focus in the background, which prevents edits. A text-only observation
without the number of that very field, an OCR element, a disabled or masked field or an uncertain recipient
cannot authorize input. The person reviews each edit inside Vayun.
Recheck image equality before dispatch. Use only addressed Win32 messages,
without attaching input queues, preparing focus or copying text.

The Rust driver accepts one line of up to 200 BMP characters with
control and formatting restrictions, or one supported navigation or
editing key. The deadline is 1.5 seconds with at most 75 ms per input
message. Before and after each message, check for interruption, changed
caption, different focus, masking, clipboard sequence and recipient.
Windows cannot atomically bind these checks to the application's handling
of a message. A change inside the same control can escape detection.
An edit can be partial. Inspect the window with a new approval and never
repeat a failed or uncertain edit. No real editor has qualified yet.

### Background Handoff on Windows

In the isolated `native-runtime` package, start a new authenticated MCP
`run_task` with `mode: "act"` and a task model that accepts images: a keyless Ollama or LM Studio one, a
hosted or custom one, Qwen Omni or Streaming. Keep voice and early start off. In Private mode only a window of the
picked app is used, and no realtime model runs. Use the saved
background input preference, pause on input and the directed background
settings above. The profile is `multi-editor` unless the
desktop process selects another value for `VAYUN_NATIVE_HANDOFF_BACKGROUND`.

| Value | Proposals after a separately approved image |
| --- | --- |
| `gestures` | Left, right or double left click, anchored scroll or drag. |
| `editor` | The same gestures and at most one edit of an already focused text box per task. |
| `multi-editor` | The same gestures and up to three distinct edits with independent approvals and fresh images. |

An unrecognized value disables this path. Selecting Background
on the bar is independent. The Drive and bar editor switches cannot grant
editor permission to Handoff. Keep `VAYUN_NATIVE_BACKGROUND_READ` unset.
The client cannot select a profile, pass a background flag to override
the route or authorize an action by sending a plan.

The first approval names the model and tells the person that the
MCP client receives the summary. Every later image and input requires a
fresh question inside Vayun. The local verification and profile limits
described below apply. Only the approved model receives
the task and approved images for planning. A new task cannot reuse the
window binding or capture from another task. There is no stream, batch,
voice, note or prior task on this route, and no step that
[takes over](#a-step-that-takes-over) the mouse and keyboard. Only you can
[change it](#changing-a-local-instruction) while it runs. Changing the
background preference or disabling MCP cancels the active Handoff.
Handoff also checks the original scope while the request is waiting
for the overlay and again at worker admission. Changing scope twice
cannot revive an earlier request.
This opt-in has offline coverage only. Live interaction with covered
windows still requires a separate controlled check.

### Local Background editor on Windows

The Background bar can propose edits with the settings above. The bar
and MCP Drive have separate variables, so taking edits out of one keeps
them in the other.

The bar and Handoff allow up to three edits per task, with a local or a hosted model. These
profiles reject repeated edits
even after they leave the model history. The session counts the edits as well, and refuses one more than the
question named. Typed text must be part of the
literal goal and key names must be canonical. A fresh approved image is
required between edits. A revoked proposal ends further editing.

With `VAYUN_BACKGROUND_MULTI_EDIT=0` the bar allows **one edit per task** subject to the
same bounds and Windows checks as MCP. It must request an image first.
The read prompt explains the local focus and masking checks. The
edit gets a separate local prompt showing the proposed action and
field location. Dispatch must match the original profile, app, driver
session, window and control. A pause that discards a proposed edit
does not replenish this allowance. In Background mode an edit that was
refused before its first event does not use it up.

After dispatch the planner must obtain a new approved image. It gets
a generic status in the recent step history. The input value, key and
driver receipt are removed there. Both the task and images can contain
sensitive text. Only the model named in the first question
receives them. A follow-up from the bar can add the previous request and
summary after its own question. Saved notes go along by the
[usual rule](#app-notes-on-the-windows-bar). No stream,
remote caller, voice or checked batch can join this
profile. Disable the bar editor by setting its variable to `0` and
restarting the isolated desktop.

A separate local capture checks for a visible change after dispatch.
The driver can acknowledge dispatch without confirming the effect of
the gesture. Verify the result with a fresh approved read. Never replay
uncertain input.

For a foreground visual plan, `region_change` compares a clipped 25 by
25 pixel patch centered on the verified OCR target of a click, double
click or scroll. The check uses existing approved PNGs. No caller-supplied
point, background region check, extra polling or external MCP plan is
accepted for this feature. See the [test report](../qa/windows-runtime/surface.md).

### Windows foreground Drive

The default Windows Cargo features include `native-drive`. A normal desktop
launch selects Rust for foreground Drive, including sessions with Decision and
Vision enabled. `VAYUN_NATIVE_DRIVE=0` on the desktop process returns to the
legacy bridge. `1` selects the default. Leave `VAYUN_NATIVE_AGENT` unset.
The standard Windows build uses the compact release profile
[`native-release.toml`](../src-tauri/native-release.toml) of [the measurements](../qa/visual-drive/README.md).

The app selects a worker once, when admitting an idle task. MCP must be
enabled with a configured model. Background input, microphone, automatic
voice startup, realtime brain and external task policy keep their previous
routes. Handoff has an independent selection rule. The app never replays
a rejected or interrupted action through a different backend.

The [Windows Drive selector](../src-tauri/src/app.rs) now accepts a saved
**Start while I am still speaking** preference on an ordinary foreground
MCP task while voice is off. It checks for a pending or active voice
request before replacing a stale worker and again during admission.
An explicit early, steering or background command cannot opt in. This
exception excludes Private mode, Demo, active microphones (including
Dictation), spoken approvals and realtime planners. The saved option
still applies when the person turns voice back on. See the
[offline comparison](../qa/windows-runtime/quiet-drive.md).

On Windows, eligible MCP sessions with the Demo model or `VAYUN_FAKE=1`
use the Rust simulator with the current confirmation settings. Changing
the settings cancels a pending question or simulated operation. It never
answers a question or resumes a pause. Confirm All asks before each
simulated input. With just risk checks enabled, a flagged step, a risky
title or command, or an untargeted pointer operation asks for confirmation.
The simulator refuses untargeted typing and keys. Its only output is a
description. It cannot send input or obtain a desktop connection.

A repeated input needs a fresh, complete observation covering it unless
the simulator independently requires a separate confirmation. A step
flag alone cannot make a repeat eligible. Focus changes, pointer movement
and interrupted inputs keep their existing observation checks. Set
`VAYUN_NATIVE_DEMO_DRIVE=1` to keep asking for every simulated input even
after a settings update. Set `VAYUN_NATIVE_DEMO_DRIVE=0` to use the previous
simulator. The broader Drive switches and exclusions still apply.
See the [selective simulation comparison](../qa/windows-runtime/selective-drive.md).

When an approved native Drive read of a named app returns an explicit
verification or rate limit prompt in its text, the task pauses. A numeric
Retry-After delay blocks early Resume. Finishing the wait cannot resume
the session or retry a step. After the user resumes, the next operation
must be a separately approved full observation of the same app. A missing
OCR result or an image alone cannot clear this check. A still-visible
notice pauses the task again. This also covers one-app Private Drive.
Plain images are opaque and the detector only recognizes specific English
and Thai text. It does not guarantee detection on all screens.

The release worker starts the [desktop driver](#standalone-windows-driver)
from the app's own executable. It never runs an interpreter to find or
start it.

The [Windows worker](../src-tauri/src/native_agent/desktop.rs) connects
directly to that driver. It uses Win32 checks, the
[controls](../src-tauri/src/native_agent/desktop/elements.rs) that the driver lists for the approved window, and local
Windows OCR on its pixels where an app lists none. Python is not needed
for the foreground task. The caller plans the steps. The existing Rust
[plan checker](../src-tauri/src/mcp_native/plan.rs) verifies the same window
and binds visible lines to approved actions. A visual choice is valid only
for the exact PNG and window that supplied its numbered targets. Verification
uses new text or a changed image digest. The short verification budget
excludes time spent awaiting explicit read consent. Plan, provider and
observation deadlines still apply. See [usage and limits](mcp.md#sending-several-checked-steps-with-run_plan).

A step without an app reads one whole display and can click what is at a
point of it ([`desktop/screen.rs`](../src-tauri/src/native_agent/desktop/screen.rs),
[`session/screen.rs`](../src-tauri/src/native_agent/session/screen.rs)). The
question chooses the display and says that everything visible there is shared.
The question of a click names the program of the window under the point. The app
and the driver prove that window again before the click. A planner with
pictures names it `*whole screen*`, which no app can be called. Text, keys,
scrolls and drags without an app still go to the window in front. A build without
`native-runtime` still reads only the window in front.

The earlier [foreground check](../qa/foreground/README.md) exercised real
input on an earlier build. These new measurements use synthetic observations.

## What counts as 100% Rust

Write all our production code in Rust, including the Windows UI, MCP server, agent, driver,
Demo, diagnostics, optional features and every helper. Audit native dependencies and licenses.
Windows APIs, drivers, fonts and credential storage remain OS dependencies. External clients
and model services have separate requirements. Inventory build, installer and test tools separately.
Existing Python and TypeScript tests can remain development references outside the shipped product.

## Current Windows stack

The package holds programs in two application languages, Rust and TypeScript. Which processes
start depends on the task. In particular, starting MCP does not imply
that the desktop driver is running.

| Language | Responsibilities in the full Windows app |
| --- | --- |
| Rust | [Tauri 2 core](../src-tauri/src/app.rs), settings, [task model diagnostics](../src-tauri/src/doctor/native.rs), keys, hotkeys, history, [MCP stdio](../src-tauri/src/mcp_mode.rs), [loopback](../src-tauri/src/remote.rs), [Decision and Vision](../src-tauri/src/decision.rs), [plans](../src-tauri/src/mcp_native/plan.rs), eligible [task workers](../src-tauri/src/native_agent/), Windows OCR, [pixel comparisons](../native/vision/src/lib.rs), [frame selection](../src-tauri/src/native_agent/desktop/stream.rs), [audio devices](../src-tauri/src/voice/windows.rs), [local speech](../native/speech/), [voice setup](../src-tauri/src/voice_setup/packaged.rs) and the [desktop driver](#standalone-windows-driver). |
| TypeScript | [Overlay and Lumi](../src/ui/), [Settings](../src/settings/) and [approval presentation](../src/core/overlayState.ts). Vite builds JavaScript, HTML and CSS for WebView2. |

The Rust frame sampler pulls at most three frames during one approved
read of a named foreground window. Its deadline is three seconds.
It does not continuously record the desktop.

The separate [OSSS v2 decoder](../src-tauri/src/native_agent/desktop/region.rs)
reads the shared memory of the region stream, with a 32 MiB limit per frame
and a 128 MiB mapping limit. It can recycle one owned buffer between pulls in
the same approved read. The [Rust writer](../src-tauri/src/desktop_driver/stream/)
of the same layout is another mode of the app's own program,
`--desktop-stream`. The area mode of `watch_and_click` starts it in the
driver's job. While the window is moved, hidden or closed to captures, it
publishes black pixels and says that the window left. The reader refuses those.
The [64-bit Windows adapter](../src-tauri/src/native_agent/desktop/region/windows.rs)
checks the helper handshake and reads a pinned read-only mapping.
Synthetic tests use a real Windows file mapping without starting a helper.
Others start the writer as a second process that paints its own frames.
A display region can include other windows. It cannot replace the
window-only capture authorized by the bar.
[Measurements and remaining checks](../qa/windows-runtime/region-reader.md)
cover the copy and validation costs.

The speech libraries `onnxruntime.dll` and `sherpa-onnx-c-api.dll` are prebuilt C and C++ code from the
pinned [sherpa-onnx](https://github.com/k2-fsa/sherpa-onnx) wheel.

Other targets have the Python agent, [Swift and a C shim for macOS](../bridge/native/screen-stream/)
and [C for Linux X11](../bridge/native/screen-stream-linux/).
PowerShell, shell scripts, Node.js, Python test utilities and installer
scripts also appear in the repository. They have different roles from
runtime dependencies. Counting source files cannot certify a migration.
Inspect the installed files, loaded modules and child processes for
each supported configuration.

## Before migration — Freeze the contracts and baseline

Archive original release measurements and synthetic inputs for every operation and refusal.
Update [protocol fixtures](../protocol/fixtures.jsonl) before events. Separate MCP JSON-RPC from
internal events. Isolate Rust core interfaces from Tauri. Compare both implementations on a fake
desktop with one input owner. Record supported platforms, permissions and data destinations.

## Phase 1 — Remove all Python

### Native MCP is the default

The [Rust server](../src-tauri/src/mcp_native/mod.rs) handles the existing
`vayun --mcp` entry point before Tauri creates a desktop context. It offers
both tool sets by default and accepts `--tools drive` or `--tools handoff`.
Discovery works with no Python installation, bridge directory or running app.
The first tool that needs the overlay opens an authenticated connection.
An invalid command or a failed call cannot launch the desktop UI or a Python fallback.
The [test reference](../bridge/tests/mcp_reference/) is excluded from application
resources, Python wheels and source distributions.

The optional [small launcher](../src-tauri/src/mcp_main.rs) still uses
`mcp-launcher` and runs the same Rust code. On Windows the [build script](../scripts/build-windows-mcp.ps1)
writes `vayun-mcp.exe` next to `vayun.exe`. Both accept `--mcp --print-config`.
Clients using a checkout's former virtual-environment entry point must use the
[desktop command](mcp.md). Existing installed applications change only on update.

This source transition precedes final performance tuning. The
[earlier measurements](performance.md#mcp-timings-inside-rust) remain a record
of the pre-transition gates. The [Windows comparison](../qa/cutover/README.md)
separates first use from warm operations. The original latency and resource
limits still apply to release decisions. The Windows app has no interpreter. See
[what a build without `native-runtime` still uses](#what-still-requires-python-on-windows).

The server handles one active operation per connection. Status, stop and cancellation
remain available. It accepts newline-delimited client messages up to 256 KiB. Each
reader processes one frame at a time under a shared lock. Blocking reads and authentication
happen outside the lock. The app reader allows 256 KiB for handoff or 8 MiB of content plus
64 KiB for its envelope when Drive is available. Oversized frames close the link. The
proxy keeps 20 task views, each with up to 1,024 titles and an omission notice.

### Drive

The [Drive contract](../protocol/mcp-drive.json) includes `begin`, `observe`, `act`,
`run_plan` and `finish`. Both groups include `task_status` and `stop`. An accepted
Drive task belongs to its initiating connection. A reconnect never resumes input. Reserve
one opaque request ID for each action or plan and reuse that ID on retries. Reservations
last until the task ends, including after cancellation. They are limited to 4,096 per task.

`act` accepts a title and either a [version 1 action](../protocol/mcp-action.json)
or one supported literal `computer` call. For example, the following arguments target
an element observed in Notes.

```json
{"title":"Select One","request_id":"step-1","action":{"version":1,"kind":"click","app":"Notes","element":1}}
```

The Rust parser accepts literal reads, clicks, key chords, typing, scrolling, drags,
guide points and listing apps. It rebuilds the SDK call from the validated data.
Scripts, expressions, variables, multiple calls and unrecognized fields fail before input.
The existing app still receives SDK strings on its authenticated step route. Full removal
of that boundary requires a native driver and a separate review of its safety checks.

The server checks plans against a single verifiable app window. It needs full numbered
trees. An unavailable or ambiguous target, a pause, or a failed check stops the plan.
It may ask more often for shortcuts and non-ASCII labels. Recheck the app after any
interruption. Live safety checks remain separate from offline tests.

### Decision model and visual actions

The Rust server runs the English and Thai [trigram classifier](../src-tauri/src/mcp_native/plan/status.rs)
locally. It loads the synthetic examples on first use. The [saved settings](mcp.md#choosing-a-decision-model)
select the provider, model and permission to share a window. A caller cannot override them.
Private mode permits ordinary checked steps without model requests.

The calling client still writes the plan. In Act mode, a [visual choice](../src-tauri/src/mcp_native/plan/choice.rs)
can select one of 2–6 supplied actions. Every alternative needs an exact text check. At most four of
the twelve steps can be visual. The proxy checks the entire plan before its first observation.
It binds each reply to the current task, connection, observation and fresh request ID. After a
choice it rechecks the window, PNG digest, document and element bindings before sending the
chosen action through the ordinary approval path. A changed selection, stale view, invalid reply,
abstention or timeout stops the plan. A status hint alone cannot verify a step.

The existing app handles provider I/O, secrets and image permission over the existing
[status](../protocol/mcp-decision.jsonl) and [vision](../protocol/mcp-vision.jsonl) protocols.
The proxy sends at most one adviser request per step. It checks visual step results locally.
The [offline measurements](performance.md#rust-decision-experiment) cover the stdio proxy.
Eligible Windows Drive sessions now run both observation and action handling in Rust.

### Start the Python bridge on demand

With MCP enabled, [startup and settings reload](../src-tauri/src/app.rs) skip
bridge preparation when a real model is selected and the microphone, automatic
voice startup, realtime brain and early start are off. A Windows build
with the native Drive selector registered can also defer startup for
[an inactive early start preference](#windows-foreground-drive).
A cold voice-off command gets the existing disconnected event in Rust. A bridge that has started handles
its own teardown, including voice usage. The [task router](../src-tauri/src/agent.rs)
starts the Python bridge on demand for work that still requires it. It changes
workers only between tasks.

The desktop app and stdio clients are separate processes. MCP discovery and
status do not need Python. The first Drive or Handoff task can now pay the cost
of loading the driver. The [Windows checks](../qa/cutover/idle.md) distinguish
this change from the installed version and the earlier stdio timings.

The [Rust classifier](../src-tauri/src/mcp_native/plan/status.rs) owns local
status checks. Its Python counterpart is now a test fixture. The Windows
installer removes the seven retired module files during an in-place upgrade.

### Windows MCP Handoff

[Selection](../src-tauri/src/app/handoff.rs) applies to a pending MCP
`run_task` claimed by the desktop. An internal queue records that origin.
The core checks the original task type, goal and mode before admitting the
reply. It discards queued starts from a previous MCP session. A JSON flag
from the overlay or model cannot select this worker. An idle `set_mode`
before a follow-up no longer starts a process. An active task keeps its
worker and its mode. A `set_mode` that comes while it runs is for the next one:
it takes back no question and cancels no step. No interrupted request or input is retried.

On Windows builds with `native-drive`, leave `VAYUN_NATIVE_AGENT` and
`VAYUN_TASK_POLICY` unset. MCP must be enabled. Private mode, background
input, the microphone, cloud voice, early start and a realtime brain must
be off for a real planner. A silent timed Demo can keep the two inactive
preferences [described above](#windows-setup-and-scripted-tasks). Set
`VAYUN_NATIVE_HANDOFF` on the desktop process as follows. The isolated build
has [its own rules](#choosing-a-worker-in-the-isolated-build). There only `0` or
an unknown value turns this off, and nothing takes the task over.

| Value | Worker selected for a new eligible task |
| --- | --- |
| Unset | Rust runs eligible Demo and local text-only Handoff in Dry, Guide and Act. |
| `1` | Keep the explicit local planner selection for Act with a supported loopback provider. |
| `0` or unknown | Keep the prior Handoff worker. |

With no Handoff, preview, visual or background overrides, an authenticated
`run_task` in Act or Guide can use [local text](#local-text-on-windows).
The client's requested mode applies independently of the saved bar mode.
Only the originating MCP request can start this worker. It receives no
saved notes, foreground hint or recap. A change of model, microphone,
approval route or sharing scope expires queued requests even if the
setting is restored before admission. A new task needs fresh consent.
The worker never accepts a follow-up. No declined step is retried in
the compatibility worker. See the [offline checks](../qa/windows-runtime/migration-14.md).

In a default build the local Dry worker can accept an authenticated
MCP `run_task` for Ollama or LM Studio, with pause on input enabled and
spoken approvals disabled. Keep the preview and agent overrides unset.
The worker asks before sending the request to the local model. It can
return an answer or preview 1 to 16 proposed steps, after one look at an app that has a question of its
own. It has no input and no access to the bar's notes, previous requests
or foreground hint. Start a new task for another request. A refusal,
scope change or stop never sends the same request to a second planner.
The [offline measurements](../qa/windows-runtime/dry-handoff.md)
time a fixed proposal and cancellation without a real model.

With `VAYUN_NATIVE_HANDOFF=1`, setting `VAYUN_NATIVE_HANDOFF_PREVIEW=1`
also enables a single suggestion in Dry run and Guide with a loopback model.
The first input proposal is shown as a preview and ends the task. No write
can run in this worker, including after a change to Act. A new task must
be admitted separately for that mode.

#### Local visual Handoff on Windows

In the isolated build a local model that accepts images gets this route
without a variable. In the default build, for an experimental visual `run_task`, set both
`VAYUN_NATIVE_HANDOFF=1` and `VAYUN_NATIVE_HANDOFF_VISUAL=1` on the
desktop process. Use an image-capable built-in Ollama or LM Studio
profile with native Drive enabled. Choose a foreground **Act** task,
pause on input enabled, and voice approvals disabled. No live voice
session may be requested or running. Only Core can admit the pending
remote request. A client or model cannot supply either opt-in, a
different address or an image through the command. An eligible visual
worker accepts the standard bar start with picture confirmation support.
It discards Core's saved app notes and foreground hint. Its initial
consent identifies the local service and model, with separate questions
for every read and input. It receives no Drive frame lease. The new
visual workflow uses the same checks and turn budget as the local bar.

In the isolated Windows package, a claimed local visual Handoff may
also use the [checked plan subset](#checked-plans-on-the-windows-bar).
The local model can propose a plan after an approved foreground image.
Vayun asks locally for each check and input of the plan, including when the client
supports forms. Outside a plan the form gets
[the questions without words of a window](mcp.md#where-to-answer-a-permission-question). The client receives task status and the summary. The
approval text, OCR rows and comparison pixels stay local.
Entering Private mode ends the task. A pause or a changed input setting
discards the pending plan and waits for Resume. Neither an MCP field nor a planner reply
can enable this worker or supply an existing approval.

The separate bar flag `VAYUN_LOCAL_VISUAL_AGENT` cannot enable this
route. Removing the visual Handoff flag restores the previous routing.
Ineligible settings retain the other Handoff routes, which can use the
interpreter. A refusal or failure within the native session ends that
attempt without a second backend. See the [offline measurements](../qa/windows-runtime/visual-handoff.md).
No local server or real desktop was exercised in this comparison.

#### Experimental cloud Handoff

In a `native-runtime` build the Rust
[cloud transport](../src-tauri/src/native_agent/planner/cloud.rs) serves
eligible Act, Guide and Dry run tasks with OpenAI, Anthropic, Google, DeepSeek,
OpenRouter or a custom server, and with Qwen Omni and Streaming through their own connections. `VAYUN_NATIVE_CLOUD_HANDOFF=0` turns it off for
MCP, and the refusal names that switch. The compatibility build still needs
the value `1`. It works with the main switch unset or set to `1`. The main rollback
value `0` disables both previews. The desktop alone can select a hosted
route. Its address comes from the built-in list or, for a custom server, from
Settings or `VAYUN_API_BASE`. No API key can enter the invocation. The main
model name remains configurable and must support the provider's text
interface and JSON output. See [destinations and data](privacy.md#optional-rust-agent-on-windows).

One worker owns the request, deadline and action history. The budget is
40 turns, 90 seconds per turn, 15 minutes of model and driver time per plan and
4000 bytes for the words of a final answer. A turn is a request to the model. The look
that Vayun proposes after an input takes none. A reply with its thinking can have 256 KiB. The numbers in the
questions come from [one file](../src-tauri/src/native_agent/planner/limits.rs).
The connection timeout is 3 seconds for loopback and 15 seconds for
hosted HTTPS, within the same turn. A denial (403) and missing resource
(404) produce separate fixed messages. Provider error bodies stay out
of task events. A text-only task may finish without a desktop action.
Each reply must contain one proposal or a final answer. A step that is not
allowed ends the task. An answer that proposes nothing, such as plain words or
a broken object, does not. Nothing is done, the model is told so with its next
request, and Vayun asks before it looks at the app again. If nothing was looked
at yet, it asks before the model is asked again. The fourth such answer or
refused step in a row ends the task, and each request counts. A guide looks
again within the yes for its looks. A dry run ends. A text that is too long to
show in one question goes back to the model with the reason in the same way.
In a background window the model then gets the new look without the reason.
The driver requires
a fresh read of the named app for input. A later read is mandatory before
another input or a final answer. Changing providers or the active task
key, enabling Private mode or disabling MCP cancels the cloud task. There is no automatic
fallback to a second worker after admission.

Cloud Handoff without the preview flag and unsupported Handoff modes
still use the previous backend. The local and cloud text planners
ask for model consent and separate desktop approvals. Pausing revokes
a pending proposal. Resume asks for consent again or a fresh read of
the same app. A pause while the model works drops that request, which
still counts, and Resume asks before another one. A single look, a search
with captured pixels and an edit of a background text box that were under
way end the task, because their one permission is used up.
A changed goal needs its own approval, as described above.
The local text planner sees captions or, in the isolated build, [controls](#work-without-pictures), so it cannot
assess what only a picture shows. The hosted one sees
the approved window, as described next.
See [the local checks](../qa/status-handoff/README.md),
[cloud preflight and startup measurements](../qa/cold-cloud/README.md)
and [the follow-up Windows and OpenAI checks](../qa/cloud-default/README.md).

#### Pictures for hosted models on Windows

In a `native-runtime` build the
[picture route](../src-tauri/src/native_agent/planner/pictures.rs) gives a hosted planner what the
[local visual planner](#local-visual-act-on-windows) has: the picture of the window that was just
approved, click, scroll and drag at points of it, [checked plans](#checked-plans-on-the-windows-bar), and a
new read after each input. The desktop still checks each point against the same window.

| Task model | Form of the picture | Points in the answer |
| --- | --- | --- |
| OpenAI, OpenRouter, Google, DeepSeek, Custom | `image_url` part with a data URL | pixels of the picture |
| Anthropic | `image` block with base64 | pixels of the picture |
| Qwen Omni | `input_image_buffer.append` on 0.2 s of silence, after the text | 0 to 1000 in each direction |
| Streaming (Gemini Live) | `realtimeInput.video`, after the text of the same turn | 0 to 1000 in each direction |

The sizes follow `screenshot_budget.py` and `live_brain.py`. A chat model gets as many pixels as the
driver took, so its points need no conversion, and the rules of the request name that size. Points on the grid
become pixels with the rounding of Python, and one outside of the grid ends the task.

Anthropic is the exception. As its guide to coordinates says, its server scales a picture of more than 1568 patches
of 28x28 pixels, and the model then points at pixels of the scaled one. That is the case for a window of 1280 pixels
in width and more than 952 in height. Vayun scales such a picture before it is sent, names the new size and moves
each point back to the window. It does so for the provider Anthropic and for a model with `anthropic` in its name,
as at OpenRouter. A server of your own that passes such a model on under another name is not recognized. Python does
none of this, so its points can miss there.

Python has no list of models that accept images. It sends the picture to all of them, and a refusal ends
the task. Vayun does the same here, with one difference: when a server says that the model takes no
pictures, the same turn goes on once with captions, and Vayun remembers that model until it
restarts. Its next task gets [the controls as text](#work-without-pictures). A refusal in other words ends the task with a fixed reason and is not repeated.

A [background task](#directed-background-input-on-windows) gets the picture of its one window in the same form,
with the rules and limits of the local background planner. It has no captions to go on with, so it ends when the
model takes no pictures, and `VAYUN_HOSTED_PICTURES=0` keeps it from starting. The next task of a model that
refused a picture works from the controls.

The tests use a server on the same PC and prepared answers. No hosted provider, real window or
input was used. See [what is sent](privacy.md#window-pictures-for-hosted-models).

### Windows foreground Agent preview

This section is about a build from source without `native-runtime`. The
installed app runs every task in Rust. There this switch turns tasks off.

The [Rust task backend](../src-tauri/src/native_agent/mod.rs) can now run
inside the desktop app. To exercise a reviewed development build on Windows,
exit Vayun first and set `VAYUN_NATIVE_AGENT=1` only in the environment of
that desktop process. The MCP client settings do not change. Relaunch without
the switch to return to the standard backend. This is not enabled by an update.

- The app chooses the backend before interpreter discovery or provider key
  lookup. An unsupported request stops without switching engines or retrying
  input. The normal desktop backend, voice and setup of such a build still
  depend on the Python runtime.
- For Drive, Codex or another harness plans the task. The app parses the
  existing MCP action subset as data, including literal read calls used by
  recovery. It never evaluates code. Each read and input needs approval.
  The Windows worker handles lists of controls, local OCR, clicks, scroll, drag, pointer moves,
  a subset of chords and single-line typing. Esc remains reserved for stopping.
  Dry and Guide preview input. Launch and app activation remain unavailable.
- For a direct task, the [local planner](../src-tauri/src/native_agent/planner.rs)
  requests one proposal at a time from Ollama, LM Studio or a custom loopback
  server. Except for [visual Act](#local-visual-act-on-windows) and
  [local visual Handoff](#local-visual-handoff-on-windows), feedback
  includes only a short caption or, in the isolated build, [the controls](#work-without-pictures). The planner cannot
  infer visual targets from a caption alone. It requires an app read before and
  after input and limits each task to 40 calls, 90 seconds per call and
  15 minutes of model and driver time. Private mode, task policies and voice require
  the standard backend. See [privacy](privacy.md#optional-rust-agent-on-windows).
- The [driver adapter](../src-tauri/src/native_agent/desktop.rs) communicates
  directly with the desktop driver over protocol 6. One observation can
  authorize at most one input. A different window, changed pixels, stale
  observation, obstruction, focus change or manual input during validation
  stops dispatch. An ambiguous result is never retried. The preview uses the
  [driver inside `vayun.exe`](#standalone-windows-driver).

The [Windows measurements](../qa/native-agent/README.md) cover protocol and
resource costs only. Validate focus restoration after local consent, overlay
occlusion, blinking cursors, high DPI, physical intervention and cancellation
during global input on a controlled desktop before widening this preview.
The last Win32 check and the driver's actual delivery are separate operations.
Complete cloud, voice, private scope, steering, pause/resume and unsupported
action parity before removing the remaining Python backend.

### Remaining driver work

Keep the TypeScript UI and WebView. Rust programs replace the C# desktop and region capture helpers.
Preserve their protocols, process lifetimes and permission boundaries.
Replace the Python extension boundary of the Rust accessibility reader with a native Rust interface.

Keep `vayun.exe --mcp`, `--mcp --print-config`, tool filters and [client configuration](mcp.md).
Serve stdio from Rust. Reserve stdout for protocol messages and scrub diagnostics on stderr.
Check discovery, capabilities, cancellation, disconnects and simultaneous sessions with fixtures
for Codex, Claude Code, Cursor and a client without form support. Keep loopback authentication,
task ownership, one active task, limited status visibility and stop access.

Measure the idle app separately from its MCP clients. Open one, two and four stdio sessions, then
close them in reverse order. Record private bytes, CPU time, process and handle counts per session
and in total. Repeat with a disconnected pipe and with the client exiting during a pending request.
After a bounded cleanup period, verify that no orphan workers remain. Report the incremental cost of
another open client separately from resources retained after disconnect.

Preserve Drive (`begin`, `observe`, `act`, `run_plan`, `finish`), handoff (`run_task`, `set_mode`),
`task_status` and `stop`. Drive must still work without a Vayun model key. In Drive, Codex or the
calling client plans the steps. In a handoff, Vayun's agent plans them. An optional adviser can
classify status or choose among supplied actions. It cannot approve or execute a step.
Preserve decision provider and model selection, separate key storage and explicit key tests.

Replace code strings with Rust commands and a versioned schema for targets, inputs, checks and
request IDs. Translate only documented literal `act(code)` calls into those same commands.
Reject unsupported Python before input and return a typed alternative. Never execute code or
silently switch engines. Document this breaking change and migrate clients before retiring the old release.

Port the checks in `gate.py`, `arbiter.py`, `hands_off.py`, `scope.py` and `drive_input.py` before
enabling commands. Keep per-step approvals, pause on user input, Esc twice, live settings,
request deduplication and fresh observations after uncertain results. Route forms only to the
owning request. Show local questions on Lumi and the panel when the client cannot ask or the
user chooses Vayun. Expire stale answers. Respect refusals, read-only policies and Dry run.
Keep Private mode limited to one app with history off. Redact secrets before logging or
relaying events. Test lost connections, late replies and policy changes during an action.

Replace the [agent loops](jiuwen-agent.md) with Rust orchestration over the same checked commands.
Verify handoff, follow-ups, Guide, Demo, task policy, provider requests, cancellation and budget limits.
Keep model loading lazy. Cover local status classification, [optional vision](local-model.md),
[voice](live-voice.md), microphone controls and streaming sessions. Resolve inference, speech and
realtime dependencies here. Port diagnostics and remove the Python bundle from Windows packaging.

**Exit gate.** Verify all supported paths in a clean VM without Python, including `--doctor`,
optional features and every child process. Any embedded interpreter, Python extension or runtime
fallback blocks Phase 2. Keep the existing WebView UI working through this gate.

**State of this gate.** The build refuses a package with a Python file, an extension module, an archive or a program
that is not native x64 code, and CI checks the packaging scripts on Windows. Still open: a build and an
installation on a clean Windows VM, an upgrade from a version with Python there, every child process and loaded module,
and the comparison with the original version.

## Phase 2 — Remove all C#

The installer, its build and the repository hold no C# source or program of Vayun's own any more. The same build checks
refuse one. The exit gate below still needs a run on Windows.

**Visible pixels only** exists in the Windows build without Python as a [setting](using.md#visible-pixels-only-windows)
that is off by default. Every accessibility call of the app and its driver goes through
[one door](../src-tauri/src/accessibility.rs), which this setting shuts. Tests run whole tasks from the bar, from
Handoff and from Drive with an adapter that fails on such a call, and there was none. They also run the local
search, repeated clicks and the area mode with its stream, which never open that door, with or without the setting.
[Visible pixels only](../qa/windows-runtime/visible-pixels.md) names the code and the test for each rule below, what
stood in for Windows, and the steps to check there. The comparison of snapshots with local change detection is open.

Without that setting `observe` and the [plan checks](../src-tauri/src/mcp_native/plan/tree.rs) rely on the
accessibility tree. In the replaced driver even an image request could use Windows UI Automation to resolve an application.
Vayun can also query a focused control during typing, or a covered control during a click.
Test the entire path with a diagnostic adapter that fails on any accessibility call, from discovery
through post-action verification. An image-only response does not establish how the image was obtained.

Rust programs replace both C# helpers. Keep TypeScript, the WebView and an accessibility
adapter for element IDs, label checks and tree expectations. Offer **visible pixels only** mode where
permitted. Capture only the approved region and verify window geometry and identity.
Disable accessibility tree reads, DOM access, hidden controls and background input in this mode.
Bind each proposed point to a frame and recheck the target before sending visible input.
Reject tree-only steps and any action whose risk checks need unavailable evidence.
A pixel change cannot prove a successful submission. Require fresh evidence of the expected outcome.
Stop on occlusion, stale frames, focus or scale changes, ambiguous targets and protected surfaces.
Respect app and project access rules. Pause for challenges or rate limits and return control to the user.

The Python bridge's [screen streaming](../bridge/openskydive_bridge/screen_stream.py) supplies regional
frames for local checks on macOS and Linux. [MCP visual choices](../src-tauri/src/mcp_native/plan/choice.rs) request snapshots.
Start capture on demand. Keep only the latest complete frame in a bounded buffer and drop superseded
frames. Bound dimensions, bytes, capture rate, wait time and concurrent encodes. Require a fresh
sequence after input. Release buffers on idle, pause, revocation, stop or client loss. Never record
video or upload a continuous feed for MCP. Keep image consent separate and invalidate pending choices
on model, permission or target changes. Private mode blocks decision requests.

A useful design reference is [FlashCUA's session loop](https://github.com/Pranjal2041/FlashCUA/blob/main/live/session.py#L500-L514).
It retains the newest frame for visual processing. Its [inference stack](https://cmu-l3.github.io/blog/2026/flashcua/)
can begin processing a frame before the next instruction. It also uses
compressed deltas over QUIC. Its reported latency depends on a dedicated
inference server and cannot predict the response time of the OpenAI Decisions
API. The current Vayun [vision route](../src-tauri/src/remote/vision.rs) binds each image to a task and an
observation and consumes it once. It has no equivalent persistent inference session.

The [first Windows experiment](mcp.md#local-frame-streaming-on-windows)
samples the approved window during one read. Rust owns pacing, validation,
revocation and selection of the latest complete frame. The desktop
driver supplies the PNGs. The [private socket fixture](../protocol/mcp-frame.jsonl)
negotiates cancellation support. The desktop pins each approval to the
requesting connection, task and step. The indicator only enables cancellation.
A separate user prompt grants access. The writer rechecks the window,
the manual input counter, cancellation and the absolute capture deadline.
A subsequent input must still pass an independent fresh capture check.

Capturing while Codex plans would require a separate scope and consent.
Keep at most one decision in flight. Measure idle CPU, peak memory, frame
age at action, bytes shared and p95 time to a verified result. The
[upstream research setup](https://github.com/Pranjal2041/FlashCUA/blob/main/live/README.md#L128-L134)
uses different connectivity and recording defaults.

Compare snapshots and local change detection on identical sequences. Include a delayed dialog,
a static window, a moving spinner, two overlapping windows and a manual interruption during approval.
For each, count captured frames, frames shared, calls to the adviser, stale actions prevented and
correctly verified results. Reject a speed gain that comes from skipping a check or sending more data.

**Exit gate.** Remove both C# binaries and their packaging hooks. Inspect installed artifacts,
child processes and loaded modules. Any remaining dependency on C#, a managed runtime or Python
blocks Phase 3. Require equivalent input, observation, privacy and stop behavior before UI work.

## Phase 3 — Remove TypeScript and the WebView last

Prototype the same Settings page and transparent overlay with iced and egui. Choose using keyboard
navigation, screen reader support, Thai shaping and IME, multiple displays, DPI changes, focus,
click-through, accessibility of approval prompts and measured idle cost. Port setup, Settings,
the bar, Lumi, Guide ink, tray, shortcuts, notes, history and updates. Preserve saved choices and key names.
Retire frontend assets and WebView dependencies from [packaging](building.md) after upgrade rehearsals.

**Exit gate.** Verify the full installed app and helpers in a clean Windows VM. No production
path may rely on TypeScript, JavaScript, Node.js, a WebView, C# or Python.

<a id="mandatory-gates-for-every-change-and-every-phase"></a>
## Functional checks and phase benchmarks

The [phase comparison](performance.md#rust-migration-phase-comparisons)
defines each pair. Phase 1 starts at `70aabdfa`. Phase 2 starts immediately
before C# removal. Phase 3 starts immediately before TypeScript and WebView
removal. Each phase keeps one fixed reference through all its fixes.

- Use generated frames, fake inputs, mock providers and disposable settings. No personal desktop,
  credentials, live model calls or external services in automated checks. Keep the existing
  [Windows test limits](../native/guard/README.md) across all child processes and run suites serially.
- Check behaviour, approvals, interruption and privacy during development. Intermediate
  performance measurements are optional diagnostics. A change in timing or memory during
  migration does not stop functional work.
- After feature migration, compare the phase-end release build directly with that phase's
  original release. Use the same machine, workloads, settings, pacing and test limits.
  Repeat cold, warm, idle, active, cancel, stop and reconnect runs. Publish [measurements](performance.md),
  variability, failed runs, package size and the protocol used to collect each metric.
- After the migration of a phase, optimize speed and resource use. The end build must be better than the
  original in every metric below, not only as good. The one exception is a value that cannot get better,
  such as zero external requests, and it must then be equal. Name each such value in the report.
  The [comparison kit](../qa/windows-runtime/phase-bench.md) applies this rule on a Windows PC.
- Performance: check median and tail latency separately for startup, observation,
  frame age, input, approval display and stop. Compare throughput on identical completed work.
- Resource use: check CPU time and utilization, RAM (steady, peak and after stop,
  including committed memory and working set), GPU utilization and memory, handles, threads, disk space,
  disk I/O and network requests and bytes across the entire process tree. Check for growth over cycles.
- Each metric must pass independently for every workload against the original build of that phase.
  No averages across cases and no trade-offs between speed and resources. Missing, noisy or
  inconclusive evidence blocks installation, default rollout and release. If tuning is needed,
  compare the corrected end build against the same frozen reference.
- Roll out by opt-in builds. Switch only when idle. Keep the previous installer and backward-readable
  settings, protect existing credentials and test downgrade. On failure stop, discard pending input,
  restore the prior build and require a fresh observation. Never replay an interrupted action.

Gate other platforms separately. Replace macOS Swift capture, retain signing and permissions and
resolve MLX inference. Replace [Linux](linux.md) Python AT-SPI access and C X11 capture.
Record Wayland and voice gaps. Keep existing packages until each platform passes its own checks.
