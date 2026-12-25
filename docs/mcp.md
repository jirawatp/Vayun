[← Vayun](../README.md) · [All guides](README.md)

# Use Vayun from other agents (MCP)

```mermaid
flowchart TB
  caller(["Claude Code or Codex"]) -->|"MCP over stdio"| mcp["<b>Vayun --mcp</b>"]
  mcp -->|"socket on 127.0.0.1, with token"| app["<b>Vayun app</b><br/>overlay, Allow or Skip"]
  app -->|"Drive: the caller's act code"| apps[["Your apps"]]
  app -->|"Hand off: Vayun's agent, your key"| apps

  classDef person fill:#dbeafe,stroke:#2563eb,stroke-width:2px,color:#1e3a8a
  classDef core fill:#ede9fe,stroke:#7c3aed,stroke-width:2px,color:#3b0764
  classDef outside fill:#f3f4f6,stroke:#6b7280,stroke-width:2px,color:#111827
  class caller person
  class mcp,app core
  class apps outside
```

Turn on Settings → Privacy and safety → *Let other agents use Vayun (MCP)*. The MCP server is the app
itself, started with `--mcp`. It talks to the running app through a socket on 127.0.0.1 that only clients
with its token can use. The command depends on how you installed Vayun:

| Installed from | Command |
| --- | --- |
| macOS disk image | `/Applications/Vayun.app/Contents/MacOS/vayun --mcp` |
| Windows setup `.exe` | `%LOCALAPPDATA%\Vayun\vayun.exe --mcp` |
| Linux `.deb` | `/usr/bin/vayun --mcp` |
| A checkout (`scripts/start.sh`) | `bridge/.venv/bin/vayun-mcp`, on Windows `bridge\.venv\Scripts\vayun-mcp.exe` |

Or run the installed app with `--mcp --print-config`: it prints the Claude Code, Codex and Cursor entries
below with the binary's full path filled in, then exits without starting the server.

On Windows the release build has no console window of its own, so in PowerShell use the `| Out-Host` pipe,
which makes PowerShell wait for the command and print what it says (not tried on Windows):

```powershell
& "$env:LOCALAPPDATA\Vayun\vayun.exe" --mcp --print-config | Out-Host
```

For Claude Code on macOS:

```bash
claude mcp add vayun -- /Applications/Vayun.app/Contents/MacOS/vayun --mcp
```

In PowerShell on Windows:

```powershell
claude mcp add vayun -- "$env:LOCALAPPDATA\Vayun\vayun.exe" --mcp
```

On Linux, put the `.deb` command after `--`. In a checkout, run
`claude mcp add vayun -- "$PWD/bridge/.venv/bin/vayun-mcp"` from its folder.

For Codex, in `~/.codex/config.toml` (allow 10 minutes, because a step waits while you decide on Allow or Skip):

```toml
[mcp_servers.vayun]
command = "/Applications/Vayun.app/Contents/MacOS/vayun"
args = ["--mcp"]
tool_timeout_sec = 600
```

On Windows, `command = 'C:\Users\you\AppData\Local\Vayun\vayun.exe'`. TOML does not expand
`%LOCALAPPDATA%`, and single quotes keep the backslashes. On Linux, `command` is `/usr/bin/vayun`. In a
checkout, `command` is the full path of `bridge/.venv/bin/vayun-mcp`, with no `args`.

The agent can use Vayun in two ways:

| Way | Tools | Who decides each click |
| --- | --- | --- |
| Drive | `begin`, `observe`, `act`, `finish` | The calling agent, with its own model. No Vayun key needed. |
| Hand off | `run_task`, `set_mode` | Vayun's own agent, with your key. The caller gets the result. |

`task_status` and `stop` work for both. When driving, `act` takes a step title and computer-use Python code,
such as `computer.app('Mail').read()`. Each step shows in the overlay like your own, risky ones wait for your
Allow or Skip, using the mouse can pause it when enabled, and Esc Esc stops it. The agent's waiting `act` then returns
`stopped_by_user`. Only one task runs at a time, whoever started it. Of a task you started in Vayun, a
connected agent sees only its id and phase in `task_status` (working, waiting for you, paused, over), not its
steps, question, summary or failure, and it can stop it. `--tools drive` or `--tools handoff`
after the command offers only one way.

## Starting with MCP enabled

When MCP is on at startup, Vayun prepares the Drive client and leaves the built-in agent
unloaded until you ask it to work. This reduces idle memory. The first task in the panel or
through `run_task` can take a few extra seconds. With the microphone, cloud voice, early
speech or a streaming task model enabled, Vayun keeps the usual early setup for voice.
Changing MCP during a task leaves the running bridge in place.

## Where to answer a permission question

In **Settings → Privacy and safety**, turn on **Ask in my MCP client first** to let a trusted
client such as Codex show a permission form. Leave it off to answer every question in Vayun.
This choice applies to the next question in a running task. Turning it off while a form is
open returns that question to Vayun. Changing the route never grants consent.

The client must support MCP form elicitation and have an active tool request. Only the client
that started the task can receive its form. Drive associates it with the exact step in progress.
For a handoff, use `run_task` with `wait=true`. A direct model API, a background handoff,
Private mode, a question requiring a picture, or a client without form support uses Vayun.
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
  These checks recognize common SDK calls and simple aliases. They cannot predict all Python behavior.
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
