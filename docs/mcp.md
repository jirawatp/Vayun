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
Allow or Skip, using the mouse pauses it, and Esc Esc stops it: the agent's waiting `act` then returns
`stopped_by_user`. Only one task runs at a time, whoever started it. Of a task you started in Vayun, a
connected agent sees only its id and phase in `task_status` (working, waiting for you, paused, over), not its
steps, question, summary or failure, and it can stop it. `--tools drive` or `--tools handoff`
after the command offers only one way.
