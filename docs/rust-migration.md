[← Vayun](../README.md) · [All guides](README.md)

# Moving Vayun to Rust

**Status — Phase 1 in progress.** The current app and installer stay in place.
Start with Windows. Remove **all Python first, then all C#, then TypeScript and the WebView**.
Do not begin the next removal until the previous stage passes every release gate.

## What counts as 100% Rust

Write all our production code in Rust, including the Windows UI, MCP server, agent, driver,
Demo, diagnostics, optional features and every helper. Audit native dependencies and licenses.
Windows APIs, drivers, fonts and credential storage remain OS dependencies. External clients
and model services have separate requirements. Inventory build, installer and test tools separately.
Existing Python and TypeScript tests can remain development references outside the shipped product.

## Starting points

| Area | What the current checkout uses |
| --- | --- |
| Desktop | [Tauri](../src-tauri/tauri.conf.json) hosts the TypeScript [overlay](../src/ui/) and [Settings](../src/settings/). The [Rust core](../src-tauri/src/) already handles credentials, settings, shortcuts, history, remote requests and decision API calls. |
| MCP | [`mcp_mode.rs`](../src-tauri/src/mcp_mode.rs) launches the [Python stdio server](../bridge/openskydive_bridge/mcp_server.py). It connects to the running app through [authenticated loopback](../src-tauri/src/remote.rs). |
| Tasks | [`backend.rs`](../src-tauri/src/backend.rs) starts Python for the bridge and diagnostics. The [bridge](../bridge/openskydive_bridge/) owns the agent loops, approval rules, input checks, plan execution and much of voice. |
| Windows | [Runtime packaging](../scripts/bundle-runtime.ps1) includes the computer-use driver, its C# helper and a Rust reader loaded by Python. [Setup](../scripts/build-exe.ps1) also builds a separate [C# region capture helper](../bridge/native/screen-stream-win/ScreenStream.cs). |

## Before migration — Freeze the contracts and baseline

Archive original release measurements and synthetic inputs for every operation and refusal.
Update [protocol fixtures](../protocol/fixtures.jsonl) before events. Separate MCP JSON-RPC from
internal events. Isolate Rust core interfaces from Tauri. Compare both implementations on a fake
desktop with one input owner. Record supported platforms, permissions and data destinations.

## Phase 1 — Remove all Python

The default build still uses Python. Two opt-in desktop builds exercise the
[Rust proxy](../src-tauri/src/mcp_native/mod.rs). `native-mcp-handoff` selects it for
`--mcp --tools handoff` only. `native-mcp-drive` selects it for Drive, handoff and both,
including the default `--mcp` command. The release build flags are `-NativeHandoff` and
`-NativeDrive` for `scripts/build-windows-app.ps1 -WithRuntime`. Neither flag installs anything.
Both preserve the [handoff contract](../protocol/mcp-handoff.json). The server prepares
a socket at startup and connects only for a tool call. A failed call cannot switch back
to Python. The existing app still runs the Python agent, bridge, input checks and driver.

A [separate stdio executable](../src-tauri/src/mcp_main.rs) uses the same Drive engine
with the `mcp-launcher` feature. On Windows the [build script](../scripts/build-windows-mcp.ps1)
writes `vayun-mcp.exe` next to `vayun.exe`. Only the MCP client launches this executable
with `--mcp`. The running desktop app still owns permissions, settings, input and provider
requests. The launcher accepts the same tool filters and `--mcp --print-config`. An invalid
invocation exits without launching the app. See the [measurements](performance.md#standalone-mcp-launcher).

The [24-pair recheck](performance.md#rechecking-the-13-latency-increases)
met the 13 earlier timing targets against the matched combined preview. Drive shutdown
and the first Handoff call had higher p95. The preceding standalone launcher also
used less memory and CPU in a separate visual workload. The new launcher remains
opt-in. Retain the existing Python entry point and packaging until the independent
performance, compatibility and rollback checks pass.

The [connection and shutdown measurements](performance.md#connection-and-shutdown)
compare the next standalone launcher with `fa2dfdc2`. Drive close p95 improved
and all 200 CPU and memory comparisons passed across 24 pairs. Three p95 values
rose, including the first Handoff status. A [separate comparison](../qa/response/discovery.json)
also found a higher median startup with default Windows folder resolution.
Keep the Python path. Recheck first-call authentication and task start with
the same timing boundaries before considering another switch.

The [next check](performance.md#measuring-mcp-connections) did not clear
all three p95 targets. A paced profiler now reuses connected clients to
diagnose reconnects and starts without a rapid sequence of launches.
Keep the opt-in boundary. The Python MCP removal and the Rust streaming
experiment are still pending.

The [Rust phase measurements](performance.md#mcp-timings-inside-rust)
separate launch and discovery from authentication, reconnects and warm calls.
Use the opt-in `profiler-build` and `calls --instrumented` commands in the
[measurement guide](../qa/profiler/README.md). The normal launcher contains
no timing hooks. The three historical latency thresholds still apply.
The small paced cold sample and the remaining increases in warm latency
and some memory counters leave the migration gate open. Keep Python MCP
available and keep the installed command unchanged.

The preview handles one active operation per connection. Status, stop and cancellation
remain available. It accepts newline-delimited client messages up to 256 KiB. Each
reader processes one frame at a time under a shared lock. Blocking reads and authentication
happen outside the lock. The app reader allows 256 KiB for handoff or 8 MiB of content plus
64 KiB for its envelope when Drive is available. Oversized frames close the link. The
proxy keeps 20 task views, each with up to 1,024 titles and an omission notice.

### Drive preview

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

The preview checks plans against a single verifiable app window. It needs full numbered
trees. An unavailable or ambiguous target, a pause, or a failed check stops the plan.
It may ask more often for shortcuts and non-ASCII labels. Recheck the app after any
interruption. The default build keeps the Python path pending live safety checks and the
remaining [performance gates](performance.md).

### Decision model and visual actions

The same `-NativeDrive` build runs the English and Thai [trigram classifier](../src-tauri/src/mcp_native/plan/status.rs)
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
The app still uses its Python bridge and desktop driver for observations and actions.

### Remaining driver work

Keep the TypeScript UI and WebView. Wrap the existing C# desktop and region capture helpers
in Rust adapters. Preserve their protocols, process lifetimes and permission boundaries.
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
fallback blocks Phase 2. Keep both C# helpers and the existing WebView UI working through this gate.

## Phase 2 — Remove all C#

The current `observe` and [plan checks](../bridge/openskydive_bridge/mcp_plan.py) rely on the
accessibility tree. Even an image request can use Windows UI Automation to resolve an application.
The driver can also query a focused control during typing or a control under the pointer during a click.
Test the entire path with a diagnostic adapter that fails on any accessibility call, from discovery
through post-action verification. An image-only response does not establish how the image was obtained.

Replace both C# helpers behind Rust adapters. Keep TypeScript, the WebView and an accessibility
adapter for element IDs, label checks and tree expectations. Offer **visible pixels only** mode where
permitted. Capture only the approved region and verify window geometry and identity.
Disable accessibility tree reads, DOM access, hidden controls and background input in this mode.
Bind each proposed point to a frame and recheck the target before sending visible input.
Reject tree-only steps and any action whose risk checks need unavailable evidence.
A pixel change cannot prove a successful submission. Require fresh evidence of the expected outcome.
Stop on occlusion, stale frames, focus or scale changes, ambiguous targets and protected surfaces.
Respect app and project access rules. Pause for challenges or rate limits and return control to the user.

Today [screen streaming](../bridge/openskydive_bridge/screen_stream.py) on Windows supplies regional
frames for local checks. [MCP visual choices](../bridge/openskydive_bridge/mcp_plan.py) request snapshots.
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

For a future Windows experiment, let the capture worker replace one pending local frame
while Codex plans or an approved decision is in flight. Bind capture time, sequence,
window identity and a settings revision to the frame. Require a frame captured after
the last acknowledged input, discard incompatible results and wait for a verified
postcondition before continuing. Keep at most one decision in flight. Stop collection
on pause, loss of consent or task end. Keep Codex in charge of plans and limit the
adviser to the supplied choices. Measure idle CPU, peak memory, frame age at action,
bytes shared, and p95 time to a verified result. This proposal enables no new capture,
provider traffic or persistent storage. The [upstream research setup](https://github.com/Pranjal2041/FlashCUA/blob/main/live/README.md#L128-L134)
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

## Mandatory gates for every change and every phase

- Use generated frames, fake inputs, mock providers and disposable settings. No personal desktop,
  credentials, live model calls or external services in automated checks. Keep the existing
  [Windows test limits](../scripts/test_windows.py) across all child processes and run suites serially.
- Require matching outcomes, no unintended input and no privacy regressions. Compare each candidate
  with **both** the immediately preceding accepted build and the frozen original baseline.
  Use matched release builds on the same machine with the same workloads, settings and test limits.
  Repeat cold, warm, idle, active, cancel, stop and reconnect runs. Publish [measurements](performance.md),
  variability, failed runs, package size and the protocol used to collect each metric.
- Performance must never worsen. Check median and tail latency separately for startup, observation,
  frame age, input, approval display and stop. Compare throughput on identical completed work.
- Resource use must never increase. Check CPU time and utilization, RAM (steady, peak and after stop,
  including committed memory and working set), GPU utilization and memory, handles, threads, disk space,
  disk I/O and network requests and bytes across the entire process tree. Check for growth over cycles.
- Each metric must pass independently for every workload against both references. No averages across
  cases and no trade-offs between speed and resources. Missing, noisy or inconclusive evidence blocks
  progression and release. Repeat controlled measurements or fix the implementation before proceeding.
- Roll out by opt-in builds. Switch only when idle. Keep the previous installer and backward-readable
  settings, protect existing credentials and test downgrade. On failure stop, discard pending input,
  restore the prior build and require a fresh observation. Never replay an interrupted action.

Gate other platforms separately. Replace macOS Swift capture, retain signing and permissions and
resolve MLX inference. Replace [Linux](linux.md) Python AT-SPI access and C X11 capture.
Record Wayland and voice gaps. Keep existing packages until each platform passes its own checks.
