[← Vayun](../README.md) · [All guides](README.md) · [简体中文 · 检查安装状态](../README.zh-CN.md#检查安装状态)

# Check your setup

| Symptom | What to try |
| --- | --- |
| Every task plays the same export | Demo is on. Pick a provider in **Settings → Models**, save, then check permissions. For a checkout started with `--demo`, restart without that flag. |
| It asks for an OpenRouter key, and you have an OpenAI one | Pick **OpenAI** under **Provider** first, and check that the page names `OPENAI_API_KEY`. A key works only with its own provider. |
| The shortcut does nothing or opens another app | Choose **Open Vayun** from the menu bar or system tray. On a Mac, [Raycast](https://manual.raycast.com/settings) uses ⌥Space by default too. Change the shortcut in **Settings → Shortcuts**. |
| On a Mac the panel opens, but the agent cannot read the screen | Open **Permissions and key…** and check both permissions of **Jiuwen CUA**. Screen Recording and Accessibility are turned on separately. |
| A local model won't connect | Check the server and exact model ID. Ollama uses port `11434` by default and LM Studio uses `1234`. |
| A task returns HTTP 413 | The request exceeded a server limit. Start a fresh task with the remaining steps or check the gateway limit. See [screenshot handling on main](jiuwen-agent.md#desktop-screenshots-and-http-413). |

## The setup check

`--doctor` prints one line per thing the agent needs, marked `ok`, `missing` or `warn`, then a numbered list
of fixes. It checks the macOS permissions for the agent's helper (Accessibility and Screen Recording), the
Linux desktop session (X11 or Wayland), the model chosen in Settings → Models, whether that model's key is in
the keychain or the environment, and whether the agent runtime loads. It prints the names of keys and where it
found them, never the keys. It exits with 0 when the agent has everything it needs, and with 1 otherwise.

If the check reports a missing key, compare the provider in **Settings → Models** with the variable in
the report. For example, OpenAI uses `OPENAI_API_KEY`, and OpenRouter uses
`OPENROUTER_API_KEY`. The Models page says under **API key** whether the picked provider's key is set.

It also says whether the fast local model (`locate`, `watch_and_click`) is on, and if not, why not and where
[docs/local-model.md](local-model.md#with-the-installed-app) says how to turn it on. The model is optional, so
this line is `ok` or `warn`, never `missing`, and does not change the exit code. `ok` means the agent offers
the tools; the model loads at their first use, so a broken download or too little memory shows only then. With
`VAYUN_AGENT=classic` the line is `warn`, since that agent does not use them. Your home folder shows as `~`
and other folders by their last part only. Settings → Models shows the same line.
In the Windows app the line is always `warn`. It names which of the
[opt-ins](local-model.md#read-only-search-in-the-native-windows-build) are set and does not look for the files.

Add `--ping` to send the chosen model one short request as well. The request uses a few tokens on your model
account, so the check sends it only when asked.

On packaged Windows the app checks the installed provider catalogue before
a full runtime check. A missing or mismatched file prevents the model
request. The app uses the selected task provider and its key directly.
It does not follow redirects. A custom server on another computer may use
plain HTTP. A `model_address` line then warns that the key, requests and
pictures cross the network unencrypted. A successful reply says nothing about the
separate Decision Model key or Cloud Handoff. The Windows app has no
Python to load. Its `agent_runtime` line covers the files the installer
put there: the provider list, the two Rust libraries and the two pinned
speech libraries. It tests no desktop input. Folders that an older
version left behind do not change the result.

If a proxy is set, the Windows app adds a `proxy` line. Hosted models, cloud voice
and speech downloads then pass that proxy, and so does the request of `--ping`. The
line names the place it is set in, `HTTPS_PROXY`, `ALL_PROXY` or Windows proxy
settings, and never its address or password. It is `warn` if Windows has only a setup
script (PAC), which Vayun does not run: set `HTTPS_PROXY` to the address of the
proxy, such as `http://proxy.example:8080`, and start Vayun again. It is `missing`
if Vayun cannot use the proxy and the chosen model needs it. A model on this PC never
goes through a proxy. [What the proxy sees](privacy.md#a-proxy-between-this-pc-and-a-hosted-service).

Add `--json` to print the same checks as one JSON object instead of the text report, for scripts and coding
agents: `{"healthy":false,"checks":[{"name":"model_key","status":"missing","text":"…","fix":"…"}]}`. Each check
has a stable `name` to match on, a `status` (`ok`, `missing` or `warn`), its `text`, and a `fix` (or `null` when
there is nothing to do). The names are `accessibility_permission` and `screen_recording_permission` on macOS
(or `permissions` when they cannot be checked), `desktop_session` on Linux, and `model`, `model_key`,
`agent_runtime`, `local_model`, `model_address` on Windows for a custom server without encryption, `proxy` on Windows if one is set and, with `--ping`, `model_reply`. The exit code is the same as the text report's, and key values
are never printed. `--json` and `--ping` combine: `--doctor --ping --json`.

| Installed from | Command |
| --- | --- |
| macOS disk image | `/Applications/Vayun.app/Contents/MacOS/vayun --doctor` |
| Windows setup `.exe` | `& "$env:LOCALAPPDATA\Vayun\vayun.exe" --doctor \| Out-Host` in PowerShell |
| Linux `.deb` | `/usr/bin/vayun --doctor` |
| A checkout (`scripts/start.sh`) | `cargo run --manifest-path src-tauri/Cargo.toml --quiet -- --doctor` |

On Windows the app has no console window of its own. The `| Out-Host` pipe makes PowerShell wait for the
check and print what it says.
