[← Vayun](../README.md) · [All guides](README.md)

# Use Vayun from other agents (MCP)

```mermaid
flowchart TB
  caller(["Codex, Claude Code, Cursor or another MCP client"]) -->|"MCP over stdio"| mcp["<b>Vayun --mcp</b><br/>Rust server"]
  mcp -->|"socket on 127.0.0.1, with token"| app["<b>Vayun app</b><br/>overlay, Allow or Skip"]
  app -->|"Drive with the caller's actions"| apps[["Your apps"]]
  app -->|"Hand off to Vayun's agent with your key"| apps

  classDef person fill:#dbeafe,stroke:#2563eb,stroke-width:2px,color:#1e3a8a
  classDef core fill:#ede9fe,stroke:#7c3aed,stroke-width:2px,color:#3b0764
  classDef outside fill:#f3f4f6,stroke:#6b7280,stroke-width:2px,color:#111827
  class caller person
  class mcp,app core
  class apps outside
```

Open **Settings → MCP connections** and turn on **Let other agents use Vayun (MCP)**.
Use this page to choose [where to answer permission questions](#where-to-answer-a-permission-question).
The optional [decision model](#choosing-a-decision-model) has its own page under **Settings → Decision model**.

## Connect a client

Codex, Claude Code, Cursor and other compatible clients start the Rust MCP server with
`vayun --mcp`. It uses standard input and output (stdio). The client can list tools without
the app running. To use them, open the desktop app and enable MCP. The first tool call
connects to the app over 127.0.0.1 using a local token that Vayun manages. You do not need
an API key for the connection. The Windows app needs no Python. On macOS and Linux, tasks, setup and voice use the
bundled Python runtime.

In the Windows preview installer you can also point the client at
`%LOCALAPPDATA%\Vayun\vayun-mcp.exe` with the same arguments, including
`--mcp --tools drive` or `--mcp --tools handoff`. Expand the environment
variable to an absolute path in clients such as Codex. This smaller program
shares the desktop executable's Rust server and connects to the same Vayun
app. Existing `vayun.exe --mcp` configurations keep working.

**This preview removes the Python MCP server.** If your client already uses the app with
`--mcp`, keep that command. If it points into a Python virtual environment, replace the
command with the full path to the built app and pass `--mcp` as an argument. Reconnect to
refresh the tool list.

| Installation or build | Command |
| --- | --- |
| macOS disk image | `/Applications/Vayun.app/Contents/MacOS/vayun --mcp` |
| Windows setup `.exe` | `%LOCALAPPDATA%\Vayun\vayun.exe --mcp` |
| Linux `.deb` | `/usr/bin/vayun --mcp` |
| Windows checkout, debug build | `src-tauri\target\debug\vayun.exe --mcp` |
| macOS or Linux checkout, debug build | `src-tauri/target/debug/vayun --mcp` |

For a release build in a checkout, replace `debug` with `release`. If you started Vayun with
`VAYUN_HOME` set, give the client's MCP process the same absolute folder so it finds the same app.
Run the executable with `--mcp --print-config` to print Claude Code, Codex and Cursor entries
with the binary's full path. The command then exits without starting the server.

The Windows release build has no console window of its own. In PowerShell, pipe the
output to `Out-Host` so the shell waits for the command to finish.

```powershell
& "$env:LOCALAPPDATA\Vayun\vayun.exe" --mcp --print-config | Out-Host
```

### Claude Code

On macOS, register the installed app with this command.

```bash
claude mcp add vayun -- /Applications/Vayun.app/Contents/MacOS/vayun --mcp
```

On Windows, run the following in PowerShell.

```powershell
claude mcp add vayun -- "$env:LOCALAPPDATA\Vayun\vayun.exe" --mcp
```

On Linux, put the `.deb` command after `--`. In a macOS or Linux checkout, run
`claude mcp add vayun -- "$PWD/src-tauri/target/debug/vayun" --mcp` from the repository root.

### Codex

In `~/.codex/config.toml`, create or update the Vayun entry. Allow ten minutes for a step
so you have time to choose Allow or Skip.

```toml
[mcp_servers.vayun]
command = "/Applications/Vayun.app/Contents/MacOS/vayun"
args = ["--mcp"]
tool_timeout_sec = 600
```

On Windows, `command = 'C:\Users\you\AppData\Local\Vayun\vayun.exe'`. TOML does not expand
`%LOCALAPPDATA%`, and single quotes keep the backslashes. On Linux, `command` is `/usr/bin/vayun`. In a
checkout, set `command` to the executable's absolute path and keep `args = ["--mcp"]`.

If your Codex configuration has an `enabled_tools` list, include `run_plan` to make batches and visual
choices available. Use the same approval mode as `act`. Open a new chat to refresh the tool list.

### Choose a tool set

| Way | Tools | Who decides each click |
| --- | --- | --- |
| Drive | `begin`, `observe`, `act`, `run_plan`, `finish` | The calling agent, with its own model. Drive needs no key. An optional HTTPS [decision model](#choosing-a-decision-model) requires its own key. |
| Hand off | `run_task`, `set_mode` | Vayun's own agent, with your key. The caller gets the result. |

`task_status` and `stop` work for both. Drive accepts [one checked operation per act](#sending-one-action-with-act).
Each step appears in the overlay. Risky ones wait for your
Allow or Skip, using the mouse can pause it when enabled, and Esc Esc stops it. The agent's waiting `act` then returns
`stopped_by_user`. Only one task runs at a time, whoever started it. Of a task you started in Vayun, a
connected agent sees only its id and phase in `task_status` (working, waiting for you, paused, over), not its
steps, question, summary or failure, and it can stop it. `--tools drive` or `--tools handoff`
after the command offers only one way.

## Sending one action with act

After `begin` and `observe`, give `act` a short `title` and exactly one of `action` or `code`.
Prefer an [action object](../protocol/mcp-action.json) with `version` set to `1`. For example,
if the latest observation of Notes shows element 7 as the intended button, send these tool arguments.

```json
{
  "title": "Select the Notes button",
  "request_id": "notes-01",
  "action": {"version": 1, "kind": "click", "app": "Notes", "element": 7}
}
```

The person sees `title` as your words, in quotes beside the app and the kind of step, and in the question if there is
one. On Windows the question also shows the action itself. A title that names something sensitive adds a warning.

The supported actions are `read`, `list_apps`, `click`, `double_click`, `right_click`, `scroll`,
`type`, `key`, `drag` and `point`. For a click, supply either an observed app and element
or an `x`, `y` pair. With `app`, coordinates are pixels in the latest app image. Without
`app`, they are desktop coordinates. On Windows `observe` without `app` reads the window in front, and the
point has to lie in that window.

In the Windows build without Python, a `read` or `observe` without `app` is
[one whole screen](#the-whole-screen-on-windows).

On Windows `type` accepts up to 2000 UTF-16 units and `\n` for a line break. Vayun types longer
text in parts of up to 200 units. A part also ends after each of the first 20 line breaks, because
Return can move on to another field. Before each part Vayun checks the window, the field and that you
did not touch the mouse or keyboard since the part before, also with pause on input off. It stops at
the first doubt, for example when the app shows a list of suggestions over its window.
The question says that a line break can act like Return. It must show the whole text, so text that
needs more than 4096 bytes there has to be split into several actions. macOS and Linux
keep one line of up to 200 units. `key` takes one key or one chord with `ctrl`, `alt`, `shift` or `win`,
including `Escape` and `F1` to `F24`. The question names a shortcut that closes, sends, deletes or leaves
the window, and any other shortcut that is not known to be harmless. Ctrl+Alt+Delete is always refused.
Escape goes to the app for that one approved step, and your Esc Esc stop works again right after it.
No text goes into a field that Windows reports as a password field at that moment. An app that hides
this from Windows, or changes the field while text arrives, can still get it. So never send a password
as `type` text.

Existing clients can still send a single supported SDK call with literal arguments in `code`,
such as `computer.app("Notes").element(7).click()`. Rust validates both formats before
passing an operation to the desktop app. Aliases, computed arguments, imports, loops and
multiple statements are rejected. For several steps, use `run_plan` or call `act` separately
and check each result. The usual permissions and [retry rules](#moving-clicking-and-typing-with-drive)
apply to both formats.

### The whole screen on Windows

This holds for the Windows build without Python. Use it for what belongs to no app window, such as the taskbar, its
icons or the desktop. For everything else name the app: less is shared, and you get its controls.

- A `read` without `app` asks with a question of its own. It says which screen that is, its size and the program in
  front, and that everything visible there is shared. With several screens it is the one with the window in front.
- The answer has the picture, the place of that screen on the desktop and how its pixels become desktop coordinates.
  It has no text and no controls.
- `click`, `double_click` and `right_click` without `app` go to whatever window is at that point, also the
  taskbar or a window that is not in front. The question names its program. Right before the click the
  same window must still be there and the picture around the point must be the same. Nothing is brought forward first.
- `type_text`, `press_key`, `scroll` and `drag` without `app` go to the window in front, as before. The question
  names it.
- One read covers one input. Read again after it.
- The questions about the picture and about its clicks are always asked in Vayun, never in your client's form. They
  name a program that your client may not have been told of.
- It is refused in Private mode and with Background input.

### Getting to an app on Windows

A named `observe` reads the window in front. If the app is behind other windows, Vayun asks a
second question in Act mode. After you agree it brings that app's window forward and then takes
the one read you approved. If the app has no window, a third question offers to open it from the
Start menu. There is no separate tool or action for this, so the client sends the same `observe`.

- The name has to match exactly, apart from capital letters. It can be the app's display name or
  its program file name. A path, address, command or argument is refused.
- If several apps match, or an installed app only has a similar name, nothing opens or moves. The
  result lists those names and the client can ask again with one of them.
- With several windows of one app, the one you used last comes forward.
- Each question names everything it covers. A stop, a pause or your own mouse and keyboard cancels it.
- Dry, Guide and Background input never bring a window forward or open an app. In Private mode
  only the selected app can be reached, capital letters count and no other name is returned.

`{"version":1,"kind":"list_apps"}` returns the names of all running apps after its own question.
It returns no window titles. Private mode refuses it.

## Starting with MCP enabled

When MCP is on at startup, Vayun prepares the Drive client and leaves the built-in agent
unloaded until you ask it to work. This reduces idle memory. The first task in the panel or
through `run_task` can take a few extra seconds. With the microphone, cloud voice, early
speech or a streaming task model enabled, Vayun keeps the usual early setup for voice.
Changing the one-app sharing scope or disabling MCP cancels pending
Drive steps. Begin a new task after changing scope.

### Private Drive on Windows

Select an app in Settings and pass its exact display name on each
`observe` and `act`. The [native one-app worker](rust-migration.md#private-drive-on-windows)
asks locally before each read and input. If the app is not in front it asks
before it [brings it forward or opens it](#getting-to-an-app-on-windows). It rejects unnamed reads,
app listings, global pointer commands and actions on other apps.
A `run_plan` works in the selected app only and lists no other window.
The local frame stream and Decision Model are unavailable here.
See [what the client receives](privacy.md#private-drive-on-windows).

### Local frame streaming on Windows

The native Drive preview offers a short stream for a named foreground
window. It is off by default. Start a reviewed development build with
`VAYUN_LOCAL_FRAME_STREAM=1` in the desktop environment, enable pause
on manual input and connect a fresh, matching MCP client. Use Act mode
with `observe` and an explicit app name. The permission question must
name the window, the three-frame limit and what the client receives.

One approval covers up to three local captures within three seconds.
Requests are spaced at least 250 ms apart. Two consecutive matching PNGs
end the burst early. The client receives only the requested output from
the last complete frame. An animated window can still be changing at
that point. Check the expected result before acting. Every input still
requires a new safety check and consumes its observation.

The preview requires both ends of the desktop connection to support
cancellation of an individual read. An older client, an unnamed read,
Dry, Guide or disabled manual-input monitoring keeps the single capture.
Remove the environment flag and relaunch to turn the preview off.
See [privacy](privacy.md#optional-rust-agent-on-windows) and
[the offline measurements](../qa/local-frames/README.md).

### Handing off to the Windows app

On Windows, `run_task` with the Demo model can run in Rust in Act, Dry and
Guide. Demo always uses scripted steps. A dry run lists all four steps and
counts the two simulated reads as completed. No model or real input is used.

In the build without Python, `run_task` works in Act, Guide and Dry run with every task model that you can save in
Settings, with Private mode, with **Send input directly to controls (Windows)** and with voice on. It needs no
launcher variable. Each question names the model and what it gets:

- **A model that accepts images** gets a picture of each window you approve in Act. The provider can be on this PC or
  [elsewhere](privacy.md#window-pictures-for-hosted-models). A hosted one gets it in Guide and Dry run too. In Private
  mode a local model works from the text of the picked app if that is in front.
- **A model that takes none** gets [the controls of the window as text](privacy.md#text-of-a-window-for-models-without-pictures),
  as every local model does in Guide and Dry run.
- **Dry run** may look at one app once, after a question of its own. After a no the plan is made from the task alone.

Act asks before each read and each input. After an input Vayun asks to read the same app again to check the result.
Guide names one step at a time for the person to do, looks again after each and sends no input
([more](using.md#a-guide-on-windows)). Start a new request for another task. Saved bar notes and previous turns
stay out. Cloud voice can [pause or stop the task](live-voice.md). The client gets step titles and a summary, never a
picture or a list. With **Ask in my MCP client first** on, its form gets
[only some of the questions](#where-to-answer-a-permission-question). Every question about a background window or the
picked app of Private mode appears in Vayun only. Use Drive if the calling agent should see the screen and plan the
task itself.

These variables of the desktop process only turn something off there. Any other value than `1` does it:
`VAYUN_NATIVE_HANDOFF` all tasks from other agents, `VAYUN_NATIVE_CLOUD_HANDOFF` those with a hosted model,
`VAYUN_NATIVE_HANDOFF_PREVIEW` Guide and Dry run. Vayun then gives the variable as the reason.
`VAYUN_NATIVE_HANDOFF_VISUAL=0` keeps pictures from local models and `VAYUN_HOSTED_PICTURES=0` from hosted ones.

#### In the compatibility build

An eligible `run_task` on a built-in local Ollama or LM Studio profile uses Rust in Dry, Guide and Act. Leave the
Handoff switches unset. Enable pause on input and disable voice, microphone, spoken approvals, early start, Private
mode and background input. Other tasks keep their existing workers.
[Guide and Act](rust-migration.md#windows-mcp-handoff) can share short foreground window captions after approval. No
image or OCR goes to the model.

`VAYUN_NATIVE_HANDOFF=1` before launch also lets an HTTP loopback model propose a single action at a time from these
captions. After a pause you must review the new question. Set it to `0` and relaunch to use the previous Handoff
worker. It does not change Drive. For the experimental
[local visual Handoff](rust-migration.md#local-visual-handoff-on-windows), also set `VAYUN_NATIVE_HANDOFF_VISUAL=1`,
choose an image-capable Ollama or LM Studio model and have the intended app in front. Client forms can also show text
proposed for typing before you approve the input. `VAYUN_NATIVE_CLOUD_HANDOFF=1` lets a hosted model plan from
captions of the app and size, so it cannot verify what the pixels say.

See the [routing rules](rust-migration.md#windows-mcp-handoff)
and [privacy details](privacy.md#optional-rust-agent-on-windows).

#### In a background window

For [background Handoff on Windows](rust-migration.md#background-handoff-on-windows),
the isolated build follows the saved Background input preference. It allows
gestures and up to three edits per task. Use the same `run_task` in Act mode. The client receives
the summary and cannot choose the input profile. Review each request
in Vayun. Windows behind other apps may be visible in approved images. The task model can be a local
or a hosted one. If it accepts no images, it gets the controls of that window as text and can use only those.
In Private mode only a window of the picked app is used.

## Testing background pointer input on Windows

The [isolated native package](rust-migration.md#directed-background-input-on-windows)
can address an approved background window. Turn on
**Settings → Privacy and safety → Send input directly to controls (Windows)** and
start a new Drive. Clicks, scrolls, drags and edits then come together, each with its own
question. Use `observe` on the one named app, select
an image and give `act` a new request ID. For example, a scroll in Notes
could use this action if the indicated point is in that image.

```json
{"title":"Scroll Notes","request_id":"notes-scroll-1","action":{"version":1,"kind":"scroll","app":"Notes","direction":"down","pages":0.5,"x":140,"y":230}}
```

A drag uses `x`, `y`, `end_x` and `end_y` in the same window image.
A new read is required for the next gesture. Inspect the application
result before proceeding. Never replay an uncertain dispatch.

A text read of the background window lists [its controls](#controls-and-recognized-text-on-windows) too. A click
on a number then goes through Windows to that control, and the window stays where it is. Vayun asks with the name,
state and place of the control. For a control without a name, or another gesture, it sends pointer messages to
that window as above. The real mouse is never the second choice.

Vayun can also ask to `type` or press a `key` in a standard text field that already holds focus.
Many apps draw their own fields and cannot take this input. Vayun then says so and sends nothing.
It never falls back to global input, changes the focus, opens an app or brings a window forward
on this route. `list_apps` works here with its own question. Obtain a new approved image of the exact
named app before each edit. Use the same app and supply `text` without
coordinates. An `element` number is only accepted if it is that focused text field. For example, the action object for a test
field in Notes could be `{"version":1,"kind":"type","app":"Notes","text":"Example"}`.
Use a single line of at most 200 BMP characters. The editing key names
are `BackSpace`, `Delete`, `space`, `Home`, `End`, `Left`, `Right`, `Up`,
`Down`, `Page_Up` and `Page_Down`. The recipient may refuse an edit or
accept only a prefix. Always check the result with a new approved read.
To take edits out, start the desktop with `VAYUN_NATIVE_BACKGROUND_EDITOR=0`. Use
`VAYUN_NATIVE_BACKGROUND_INPUT=0` for reads only, or `VAYUN_NATIVE_BACKGROUND_READ=0` to turn the route off.

The experimental [local visual Handoff](rust-migration.md#local-visual-handoff-on-windows)
can also propose a checked foreground plan inside `run_task`. The local
planner chooses the steps. Vayun displays the questions of the plan
even when the MCP client supports forms.

## Sending several checked steps with run_plan

Connect a fresh MCP session after upgrading. With `--tools drive` the client should list
seven tools including `task_status` and `stop`. Use `begin`, then `observe` the open app.
The main model defines the allowed actions, expected results and when to finish. It can let a
[vision model choose a branch](#letting-a-vision-model-choose-the-next-action) within that plan.
Use `run_plan` for 1–12 steps in one named app when the controls are already visible.
Use `act` for an individual action that needs a new decision, a screenshot or coordinates.

### Controls and recognized text on Windows

The Windows build without Python reads the controls that an app reports to Windows, its buttons, fields,
lists and their states. `observe` with an app name shows them under a line that starts with `Source: the controls`.

```text
Window 3, App: "Notes"
Source: the controls that the app reports to Windows (UI Automation). A menu or list that opens as a window of its own can be missing.
Tree: full
0 window Notes
	1 button Open file
	2 button (no name, at 135,35)
	3 [ ] checkbox Wrap text
	4 text field Search
		Value: "draft"
	5 text field PIN, Protected: true
```

- **Labels.** Copy everything after the number, such as `[ ] checkbox Wrap text`, or for a button or field its
  name alone. `[x]`, `[ ]` and `[-]` mean on, off and partly on. A toggle in `run_plan` needs a `tree_text` with
  the new state, such as `[x] checkbox Wrap text`.
- **What a click does.** For a named button, link, menu item, checkbox, option, tab, list entry or closed list the
  app gets the press from Windows and the mouse pointer does not move. The question says so. Everything else, a
  control without a name, a double or right click and a scroll use the real mouse at the middle of the control.
- **Keys and text.** `type` and `key` on a number put the keyboard focus on that control first. The question
  names that too. In a covered window the focus must not change, so there a number is taken only for the text field
  that already has it. A password
  field takes no text and its value and length are never read.
- **One read, one input.** A number counts only for the last read. Right before the input the driver looks for
  the control again. If its name, kind, state or place changed, or it is there twice, nothing is sent.
- **No answer.** Some apps give Windows no answer while a press opens a dialog or closes one. After about a second the
  step comes back as `failed` with a note, and the task goes on. The press may have worked, so `observe` first. In a
  background window this ends the task.
- **What is missing.** Controls that are scrolled out of view are counted, not listed. A menu, list or dialog that opens
  as a window of its own is listed only if the app reports it as a part of the one you read. `Tree: partial` means that
  the app had more or did not answer in time. Chrome, Edge and apps made with them prepare the controls of a page when
  they are first asked. Until then the list is `partial`, and a read of text alone has recognized text in its place. Use
  `observe` once more for the controls of the page.
- **How long a read counts.** A picture or list allows an input for 15 seconds, and the time a question is open counts.
  Later the answer is `not_run` with `The observation expired. Read the foreground window again.`

Some apps report nothing useful, for example games and some that draw everything themselves. Then the answer has
recognized text under the line `Source: text recognized in the window's picture (OCR)`, as described next.
A `run_plan` also uses recognized text when the list of controls has a gap. The compatibility build always does.

#### With Visible pixels only

The person can turn on [Visible pixels only](using.md#visible-pixels-only-windows). Then no app is asked for its
controls and every text read has recognized text, under a line that says so:

```text
Source: text recognized in the window's picture (OCR). "Visible pixels only" is on, so no app is asked for its controls.
```

What else a client notices:

- A task in a background window is refused before any question. The reason names the setting.
- Labels are visible text alone. `run_plan` refuses `button Open` or `[x] Wrap text` with the reason `element_label`
  and a note that there are no roles and states here.
- A step that may send, pay or delete needs `{"kind":"tree_text"}`. With `screen_change` the whole plan ends before its
  first input, with the outcome `not_run` and the reason `needs_tree_text`. Such a step has `"risky":true`, a word like
  Send or Pay in its title or label, or the key Return or space.
- Changing the setting ends a running Drive task. Begin a new one.

### Windows foreground targets

With recognized text, a line
such as `7 visual Open` identifies locally recognized window text. Use
`"element":7,"label":"Open"` and visible text alone in a `tree_text`
check. Likewise, `2 status Ready` has the label `Ready`. Check that the
center of the text is an appropriate target in the image. Each read and
input has its own approval. Overlapping or repeated labels can block a
target. Two windows with the same title are told apart once Vayun has read each of them under its own
title. Otherwise it asks for a different title. The bar may lie over the target. It lets the clicks
of an approved step through and takes yours again right after it. A key or typed text aimed at an element also requires a supported
native child control at that point to already have keyboard focus. The
worker never clicks on recognized text to acquire focus. Use a fresh approved image and
`act` for a precise coordinate when a label is unavailable.

Recognizing text for a full plan read uses the installed Windows OCR language on one visible,
unobstructed foreground window. Without a list of controls, unavailable OCR stops the plan. Numeric
IDs describe the current image and can change. A new label must match at
the same ID before another step can target it. Changes to the image after
a visual choice cause the worker to stop. Ordinary image-only reads remain
available without OCR. For the previous backend, launch the desktop app
with `VAYUN_NATIVE_DRIVE=0`. The build without Python has no other backend, so there
this turns Drive off. See [which sessions qualify](rust-migration.md#windows-foreground-drive).

In Private mode a plan runs in the selected app only. With directed background
input it runs in the named background window. The worker checks the one window
of the approved text read and lists no other. Each read and input still asks.
A `choose` step stops there, since Private mode and a covered window share no
image with a decision model.

### Example with a legacy observation

Suppose an observation shows `1 button One`, `2 button Two` and `3 text 0`.
The caller can pass the following arguments to `run_plan`.

```json
{
  "app": "Display",
  "request_id": "display-01",
  "steps": [
    {"kind":"click", "title":"Choose One", "element":1, "label":"button One",
     "expect":{"kind":"tree_text","text":"text 1"}},
    {"kind":"click", "title":"Choose Two", "element":2, "label":"button Two",
     "expect":{"kind":"tree_text","text":"text 12"}}
  ]
}
```

- Give the current element number and complete label for each input. Use `click`, `double_click`,
  `type` with one line of up to 200 UTF-16 units, `key` with a key or chord in `text`, or
  `scroll` with `direction` and optional `pages` up to 10. A `wait` takes `seconds` up to 10 and no target.
  Include a short `title` and an `expect` for every step. Arbitrary Python is not part of this tool.
- Prefer `tree_text` for a new occurrence of exact visible text. A toggle needs this check.
  `{"kind":"screen_change"}` checks only that the tree changed. It cannot prove a save, send or purchase.
  Use `"risky":true` for a sensitive step. Every step passes the same user controls as `act`.
  Permission applies only to that step. Refusal, a pause, a changed target, an unexpected
  window switch or an unmet check ends the sequence. Earlier changes stay in place.
- Supply a unique opaque `request_id` for the whole plan. It shares the same retry protection as
  `act`. Wait for the result before issuing other input. The caller can still check status or stop.
  The result reports `complete`, `verified`, `total`, and per-step results. The budget is 540 seconds,
  including permission waits. If interrupted, check status and observe before choosing the next step.
  The next observation of the same app requests a full result. Never resend an uncertain input blindly.
  Call `finish` separately once you have verified the task.

### Choosing a decision model

Open **Settings → Decision model**. Under **Saved model**, **Use the saved model for MCP plans** starts off.
An existing installation with local checks enabled continues to use the built-in classifier.
This setting affects only `run_plan`. Codex or the calling agent plans every step and supplies
the expected result. The status adviser cannot approve, select, issue or retry an action.

Under **Choose a model**, select a **Provider**. For a server, enter the **Model ID**.
For an HTTPS service, paste its **API key** or leave the field blank to use the key saved for that destination.

| Provider | Setup |
| --- | --- |
| Built-in · Offline | Compares character trigrams in English and Thai labels against a small collection of examples. No download, server or key is needed. |
| Ollama / LM Studio | Start your server locally, load a text model and enter its exact model ID. The default addresses are `http://localhost:11434/v1` and `http://localhost:1234/v1`. |
| OpenAI · Decisions | The first OpenAI option for new setups. The editable model ID defaults to `gpt-6-luna`, currently the only model listed in the [Decisions guide](https://developers.openai.com/api/docs/guides/decisions). Enter an OpenAI API key. |
| OpenAI · Chat Completions | Keeps your existing model. For a new Chat Completions setup the editable suggestion is [`gpt-5.4-mini`](https://developers.openai.com/api/docs/models/gpt-5.4-mini). |
| Google, DeepSeek, OpenRouter | Enter a model ID that supports text Chat Completions and a separate API key. Confirm the destination. Calls may incur charges. |
| Custom server | Enter an OpenAI-compatible base URL such as `http://127.0.0.1:8080/v1`. Vayun appends `/chat/completions`. Plain HTTP works only on localhost, 127.0.0.1 or [::1]. HTTPS requires a separate key. |

When using OpenAI, choose **OpenAI · Decisions** to ask a single `choice` question per check. The
answer selects one of four statuses or one of the planner's options, including a review option.
Switching APIs requires changing the provider. Existing Chat Completions settings stay as saved.
Both OpenAI options share a single decision key, separate from Codex and your task model.

**Test API key** checks the key you just entered. Leave the field empty to check the saved key for
the displayed provider and address. Testing does not save changes or enable a plan.

- **OpenAI · Decisions** runs one short, fixed test question at `POST /v1/decisions` with the
  model ID currently in the form. **API charges may apply.** Success requires the expected answer
  for that model. No task data or images are sent. A text test cannot verify screenshot quality.
  If the service rejects the model, check its name and your access. Vayun never retries with a
  different model. A timed-out request may still have reached the service.
- **Other HTTPS options** send a single GET to the displayed URL. Success verifies access to that
  endpoint only. A restricted key may lack permission to list models. A custom server may list
  them without checking credentials. See [what the test sends](privacy.md#decision-model-for-mcp-plans).

For HTTPS, review the destination and allow sharing short status messages. Screenshots require
[separate permission](#letting-a-vision-model-choose-the-next-action). Click **Apply model**, then
turn on **Use the saved model for MCP plans** under **Saved model**. Applying a different
model while the switch is already on changes the adviser immediately. Saving does not make
a test call. A change during a pending request can interrupt the plan. Observe before continuing.
Private mode disables both kinds of checks. See [Privacy](privacy.md#decision-model-for-mcp-plans)
for destinations and the data sent.

During text checks, external models receive up to four newly visible short status, progress or alert messages per step.
No matching labels means no call. OpenAI Decisions has a five-second limit for a status
request, including cold HTTPS setup. Other status providers retain their 1.5-second
limit. Each step allows at most one request. Vayun excludes only the time actually
spent awaiting Decisions from the screen verification window. The overall plan
deadline still applies. A fresh observation follows a positive or uncertain answer. During a loading wait, Vayun checks subsequent changes locally.
Missing credentials, timeout or an invalid reply stop the plan with `decision_unavailable`.
Check the model ID, base URL and key. The input just checked may already have happened.

Inspect `steps[].local_status` for a built-in hint and `steps[].decision_status` for a server hint.
`loading` allows rechecking within the original timeout. `blocked` stops the plan for review.
`ready` and `unknown` still require the caller's original check. Prefer a specific `tree_text`
for success. A change alone can also mean that an error appeared.

### Letting a vision model choose the next action

Codex remains the planner. For a branch that depends on what the app looks like, give
`run_plan` a `choose` step. Each option describes a visible condition and exactly one action
the planner is willing to take. The saved model gets to select an option, or abstain.
Regular `run_plan` steps continue to work without sharing an image with the decision model.

1. In **Settings → Decision model → Choose a model**, select **OpenAI · Decisions** for
   GPT-6 Luna or a Chat Completions model that accepts inline PNG images. Paste your decision
   API key if required. You can check it with **Test API key** before saving.
2. For HTTPS, allow status messages to go to the displayed destination. Review the
   [data sent to the model](privacy.md#decision-model-for-mcp-plans), then check
   **Allow window screenshots for action choices** and click **Apply model**.
   Enable **Use the saved model for MCP plans**. The two permissions are independent.
3. Start a Drive task in Act mode and observe the target app. Supply its exact display name
   and the actual observed element numbers and labels. Use **Turn off screenshots now** to revoke
   image sharing without changing providers or keys.

For example, suppose the preview has an icon indicating whether it contains a chart or table.
The caller can supply the following plan for a fictional export dialog. The model chooses the
format. Codex still decides whether to save or send the file.

```json
{
  "app": "Report Viewer",
  "request_id": "format-01",
  "steps": [
    {
      "kind": "choose",
      "goal": "Select the export format that matches the preview.",
      "options": [
        {
          "when": "The preview shows a table with rows and columns.",
          "action": {
            "kind": "click", "title": "Select CSV", "element": 7, "label": "CSV",
            "expect": {"kind": "tree_text", "text": "Format selected CSV"}
          }
        },
        {
          "when": "The preview shows a bar chart.",
          "action": {
            "kind": "click", "title": "Select PNG", "element": 9, "label": "PNG",
            "expect": {"kind": "tree_text", "text": "Format selected PNG"}
          }
        }
      ]
    }
  ]
}
```

- Each plan allows up to four `choose` steps within the normal twelve-step limit. Each has 2–6 options,
  a short `goal` (up to 240 characters) and distinct `when` descriptions (up to 180 characters).
  Use ordinary actions and an exact `tree_text` check. Nested choices, arbitrary code and coordinates
  are rejected. Omit passwords and sensitive data from the goal and conditions.
- The model gets one image of the named window and one request. It may answer with a one-based
  option number or `0` for review. The calling agent can inspect `steps[].choice`. The decision model
  cannot create commands, approve them or finish the task. The usual permission checks still apply.
- Before an input, Vayun takes another picture locally and checks the window and target again. A
  changing animation or cursor can prevent a match. The selected action still has to satisfy the
  caller's expected text. Stop and observe if Vayun reports a mismatch, abstention, timeout or
  interruption. Earlier verified actions remain in effect. A pending choice can be invalidated
  by changing settings. No automatic API retries or input retries are made.
- Visual choices require a visible, unambiguous window, a complete app tree and a driver-supplied
  window PNG. They are unavailable in Private, Dry and Guide modes or with the built-in text
  classifier. Use a model that can respond within eight seconds. Test with non-sensitive data.

## Where to answer a permission question

In **Settings → MCP connections**, turn on **Ask in my MCP client first** to let a trusted
client such as Codex show a permission form. Leave it off to answer every question in Vayun.
This choice applies to the next question in a running task. Turning it off while a form is
open returns that question to Vayun. Changing the route never grants consent.

The client must support MCP form elicitation and have an active tool request. Only the client
that started the task can receive its form. Drive associates it with the exact step in progress.
For a handoff, use `run_task` with `wait=true`. A direct model API, a handoff in a background window,
Private mode, a question requiring a picture, or a client without form support uses Vayun.

In the Windows build without Python, a handoff whose model gets pictures or the text of a window asks in Vayun
whenever the question can hold words of that window. In doubt it asks in Vayun.

| Question of such a handoff | Where |
| --- | --- |
| May this model plan the task | Your client's form, if the switch is on |
| May it read a window, list the running apps, open an app or bring it forward | Your client's form |
| The same for an app that your request does not name, once the model has read another window | Vayun |
| A click, drag or scroll at a place, a key or shortcut | Your client's form |
| One whole screen, or a click on something in its picture. The question names a program | Vayun |
| The look of a guide. One yes there covers up to 16 looks | Vayun |
| Text to type or paste. The model can have copied it from a window | Vayun |
| A control by its number. The question gives the name of the control | Vayun |
| The checks and steps of a checked plan. They give the text that was found | Vayun |
| All questions once you changed the task in Vayun | Vayun |

The form does not get the words that the model uses for a click, a scroll or a key. The panel in Vayun shows them beside
the question. Once you allowed the step they are in its title, which [every connected agent](privacy.md#other-agents-the-update-check-and-start-at-login)
gets. A warning that they bring is in both.

A handoff whose model gets only short captions has read no window. There the form can show proposed text too.
The first question of each handoff says which of the two applies. It holds for the whole task, also if the model refuses
a picture on the way.

If the form cannot be shown or times out, review the question in Vayun. Click the question
next to the mascot to open the panel. A decline, cancellation or unchecked answer skips the
step without asking again. No tool lets the model supply an approval as an argument.

Some clients can advertise form support and still decline automatically. In a local Codex
App Server test, `approvalPolicy = "never"` returned the same decline as a manual refusal.
Vayun honors that refusal. To answer locally in this situation, turn the switch off.
After 45 seconds without a response, Vayun asks locally. A client may still display the old
form, but its answer no longer counts. Only the connection that started Drive can send
steps or finish it. Other clients can still check status or request a stop.

Use this option only with clients you trust to ask a human. The protocol can identify the
request and its connection but cannot prove who filled out the form. The client's own tool
permissions are separate from Vayun's checks. Keep the option off for unattended clients.

## Moving, clicking and typing with Drive

Choose the permitted channel first. For an operation covered by an authorized service API or connector,
the calling agent can use that integration directly. Drive operates the desktop. If the task requires the
visible UI, stay there. For a manual step, use Guide or hand control back to the user. Never switch
channels to get around a restriction.

- Use `observe(app="Notes")` to check the target. Keep one input in each `act`. For instance, after
  moving a drag, release it and inspect the result before starting another click. An SDK double-click
  is a single operation. After a click changes focus, check the destination before typing into the
  focused field. A direct call to a specific element can address it without relying on focus.
- A repeated recognized input is refused until another successful observation covers that app,
  unless the normal gate requires a fresh individual confirmation and the user agrees. A new title
  does not make a repeat safe. App-specific observations keep the checks on other named apps.
- Pass an opaque `request_id` to `act` for each intended operation, for example `edit-17`.
  Reuse the ID if the response is lost. The same ID gets `not_run` even if the first call is still
  pending, timed out, or was cancelled. Check `task_status` and observe the result before deciding
  whether another operation is necessary. A refusal does not undo the original call. Never put
  personal information in an ID. Use 1–64 ASCII letters, digits, dots, underscores or hyphens,
  starting with a letter or digit. One MCP server remembers up to 4,096 IDs per successful `begin`.
  This protection does not span server restarts or clients. Existing clients may need to reconnect
  once after an upgrade to discover the optional field.
- An interrupted or failed input may already have changed the screen. The next command must be a
  fresh observation. New input received during a manual pause is refused, never replayed at Resume.
  Stop still works during a wait.

## Verification and service limits

Drive checks the text returned by the desktop for explicit English or Thai verification requests
and rate-limit messages. It pauses the current task, shows the reason in the overlay and tells the
caller. It does not solve challenges. Only the user should handle verification. A visible
`Retry-After` in whole seconds next to a rate-limit message sets a minimum wait for that task.
The timer never resumes the task. For other limits, follow the service's instructions.

After the user presses Resume, call `observe` again with the same app or desktop scope. Vayun requests
the full read in that scope. An incomplete tree or a failed read cannot clear the check. A persistent
notice pauses the task again. Detection is best effort. It cannot see network headers, hidden server
decisions or notices shown only in pictures. If the caller sees a challenge that Drive missed, it
should stop sending input and ask the user to take over. No input mode guarantees acceptance by a site.
