# Vayun: design and build plan

Status: draft for approval, 2026-12-15. Nothing is built yet.
Mock: https://claude.ai/artifact/CJGJ1NCxj77oiKeGEMRjGE

## What it is

A small desktop app for macOS and Windows. You say or type what you want, and
an agent does it in your apps. A glass overlay shows what the agent is doing
and lets you stop, pause or correct it.

- Shell: Tauri 2. Rust core, TypeScript UI.
- Agent and driver: openJiuwen computer-use (`openJiuwen-ai/computer-use`).
  It reads the app's accessibility tree and screenshots, clicks and types
  through its own native drivers, and draws its own virtual cursor.
- Model for now: Haiku 5.5 through OpenRouter, key from `OPENROUTER_API_KEY`.

Out of scope here: the continuous audio and video streaming engine. A
colleague builds that. It can drive the same overlay later through the same
event protocol.

## Parts

1. **Overlay (TypeScript, one Tauri window per display).** Transparent,
   always on top, click-through except on its own controls. Draws the input
   bar, the status pill, the screen ring, Guide mode ink, and the mascot.
2. **Rust core.** Global hotkeys, Esc twice, tray or menu bar item, starts and
   stops the bridge, forwards events, stores settings and history, reads keys
   from the OS keychain or the environment.
3. **Python bridge.** Wraps computer-use's `create_agent`. Prints one JSON
   event per line on stdout and reads commands on stdin. Also hosts the MCP
   server.
4. **Settings window.** The sidebar groups nine pages and supports menu search in English and Thai.
   - **Agents & models** groups MCP connections, Decision model and Models.
   - **Preferences** groups Privacy and safety, Appearance and Shortcuts.
   - **Data & app** groups Notes for one app, History and Updates.

### Events (bridge to overlay)

`heard` (voice text), `thinking`, `step` (title, number), `guide` (point,
circle, label), `confirm` (see below), `paused`, `undone`, `done` (summary),
`failed` (reason, state left behind).

`confirm` is `{type, task, id, question, allow, preview?, screen_text?, target?}`:

- `question`: the bridge's own words, shown whole in the panel under the label
  "Vayun".
- `preview`: a picture of what is asked about, a `data:image/jpeg;base64,` or
  `data:image/png;base64,` URL of at most 98304 characters, up to 480 px on its
  long side (it may be an overview with a zoomed view of the target below). A
  question that has it always opens the panel and is never answered from the
  pill. The overlay offers Allow only once the picture has loaded and is at
  most 1024 px each way; if the field is anything else, fails to load or is
  larger, it says "No picture of the area could be shown, so this cannot be
  allowed." and offers only Skip, and the allow shortcut does nothing. The
  picture is never stored, never passed to the overlay's other windows, and
  removed from the line before the core relays it to MCP clients.
- `screen_text`: text read from the person's window in the area, at most 8
  strings of at most 80 characters each, shown one line each under "Text in
  the area, as read from your window". Anything else is treated as absent.
- `target`: the assistant's own words for what it will click, at most 200
  characters, shown in quotes under "The assistant describes it as". Anything
  else is treated as absent.

All three texts are shown as plain text, never as markup.

### Commands (overlay to bridge)

`start` (text, mode, ui), `follow_up` (text, ui), `stop`, `pause`, `resume`,
`answer` (allow or skip), `set_mode`.

`ui` lists what the overlay can show. This overlay always sends
`["confirm_picture"]`: it shows a confirm's picture and allows none without
it. The bridge offers watch_and_click's area mode only when it gets this.

## Behaviour

**Input bar.** Opens with a hotkey. The mic is live while the bar is open and
has an on/off button; with the mic off, holding the hotkey talks. Typed text
works the same way.

**Three modes**, switched in the bar:

| Mode | What it does |
|---|---|
| Act | Does the task. |
| Dry run | Plans and shows each step. Clicks nothing. |
| Guide | Explains, points, circles and labels on screen. Never clicks or types. |

**States.** Idle, Prompt, Thinking, Working, Dry run, Guide, Paused, Confirm,
Undone, Done, Stopped or failed. Colour carries the state: blue is the agent
acting, amber is your move, green is finished, red is stop or failure.

**Control.**
- Stop button and Esc twice within one second cancel the task.
- The agent pauses only when you use the window it needs. Work in other apps
  does not pause it.
- Before sending, deleting, paying or entering a password, it asks and waits.
- A follow-up after Done continues the same conversation.

**Appearance**, chosen in Settings. The bar opens in one of two places, and the mascot is a separate switch, on by
default:

| Choice | What you see |
|---|---|
| Top of screen (default) | Bar and pill at the top centre. Click the pill for the step list. |
| Under the menu bar icon | A panel under the menu bar or tray icon, with the step list. |
| Show mascot (on by default) | Glide the owl or a [personal mascot](using.md#personal-mascot) in a corner, beside either bar. The pose shows the task status. |

**Shortcuts.** Global and rebindable; a clash is flagged before saving.

| Action | Mac | Windows |
|---|---|---|
| Open or close | ⌥ Space | Ctrl Shift Space |
| Stop the task | Esc Esc | Esc Esc |
| Pause or resume | ⌃⌥ P | Alt Shift P |
| Mic on or off | ⌃⌥ M | Alt Shift M |
| Hold to talk (mic off) | hold ⌥ Space | hold Ctrl Shift Space |
| Mode: Act, Dry run, Guide | ⌃⌥ 1 2 3 | Alt Shift 1 2 3 |
| Allow or skip a confirmation | ⌃⌥ ↩ / ⌃⌥ ⌫ | Alt Shift Enter / Backspace |
| Show or hide the steps | ⌃⌥ S | Alt Shift S |
| Run the last task again | ⌃⌥ R | Alt Shift R |
| History, Settings | ⌃⌥ H, ⌃⌥ , | Alt Shift H, Alt Shift , |

**Models.** Settings has a Provider field and a Model field. The config file
stores them as separate keys:

```toml
[model]
provider = "openrouter"
model    = "anthropic/claude-haiku-5.5"
key_env  = "OPENROUTER_API_KEY"
```

The one-line short form, for the command line and MCP, is `provider/model`.
Providers: OpenRouter, Anthropic, OpenAI, Google, Ollama, LM Studio, and a
custom OpenAI-compatible URL.

**MCP server.** Off by default. **Settings → MCP connections** controls access for Codex,
Claude Code, Cursor and other compatible stdio clients, and where to answer permission questions.
The [MCP guide](mcp.md) lists the tools for Drive and handoff. Every call follows the overlay's
confirmation and mode rules. **Settings → Decision model** configures an optional helper for
`run_plan`. The calling agent still plans the work.

**Privacy.** The agent sees only the app you are using unless you allow the
whole screen. Speech is turned into text on the computer. First run says what
is sent to which provider. History stays local and keeps no screenshots.

**First run.** macOS checks Accessibility and Screen Recording. Windows checks
that the driver starts. Both check the model and key, then offer a dry run.

## Milestones

| # | Deliverable | Done when |
|---|---|---|
| 1 | Overlay shell, top pill style | Hotkey opens the glass bar on Mac and Windows; a scripted fake agent drives every state |
| 2 | First-run setup and Settings: Models | Checks pass or point to the fix; provider, model and key are saved |
| 3 | Bridge and real agent, Act mode | A typed task runs through Haiku 5.5 on OpenRouter; the pill shows Thinking, then each step; a follow-up continues it |
| 4 | Control | Stop, Esc twice, the pause rule, and Confirm before send, delete, pay or passwords |
| 5 | Dry run and Guide | Dry run clicks nothing; Guide draws circles and labels and cannot act |
| 6 | Shortcuts and History | Every shortcut works globally and can be rebound; finished tasks are listed with their steps |
| 7 | Voice in | Mic in the bar, local speech-to-text, mic toggle, hold to talk |
| 8 | Popover and Mascot styles | Both selectable in Settings; switching keeps a running task |
| 9 | MCP server | Claude Code starts, follows and stops a task through it |
| 10 | Privacy mode, screen-capture test, packaging | One-app capture works; the overlay stays out of the agent's screenshots; installers for both systems |

Later: spoken replies, the Undone state (needs the streaming version's
executor), instant commands with no model call, auto-update.

## Not verified yet

These are assumptions from reading computer-use's README and agent code. Each
is checked in the milestone named.

- OpenRouter with Haiku 5.5 handles tool calls with image input through
  computer-use's OpenAI-compatible client, and the exact model ID (3).
- A custom rail can hold a tool call until the person answers, for Confirm (4).
- The pause rule can be narrowed to "the window the agent needs";
  computer-use's built-in pause reacts to any input (4).
- Dry run and Guide can be enforced in the bridge by refusing action calls (5).
- Guide needs screen coordinates from the model; computer-use exposes points
  from screenshots (5).
- Which local speech-to-text engine works on both systems (7).
- The Beebou pictures can be reused from Orbit; their licence for this repo (8).
- Whether the OS "exclude from capture" flag hides the overlay from
  computer-use's screenshots (10).
- Windows cannot be tested from the Mac this was planned on. It needs a
  Windows machine or VM with .NET Framework 4.8.
