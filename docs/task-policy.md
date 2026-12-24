# One read-only task with a local model

Use this optional Vayun bridge policy to ask about an app without giving the model permission to edit it.
It restricts a single bridge process to one task, one Private app, one local model address and the types of
observation you choose. The default Demo stays scripted. It uses no model and performs no real reads.

## Configure the next bridge

Keep cloud voice, microphone, external agents, history and update checks off. Choose a trusted local server
and local model in Settings. In Private mode, select the exact name of the app you intend to share.
Close Vayun completely so an existing process cannot handle the request with an older configuration.

Set the environment variable `VAYUN_TASK_POLICY` for the process that launches Vayun. For example, this
PowerShell assignment limits the next launch from that shell to accessibility text from Notepad and the
usual Ollama address. It sets a variable and starts nothing.

```powershell
$env:VAYUN_TASK_POLICY = '{"app":"Notepad","actions":["tree"],"model_origin":"http://localhost:11434"}'
```

| Field | Accepted values |
| --- | --- |
| `app` | One printable name matching the Private app exactly, including case |
| `actions` | A nonempty list containing `tree` for accessibility text, `image` for screenshots, or both |
| `model_origin` | `http` or `https`, the literal host `localhost` or `127.0.0.1`, and a port from 1 to 65535 |

The model must require no API key and its configured base address must equal the origin followed by
`/v1`. A mismatch, malformed policy, repeated JSON field or unknown option blocks the real agent.
An **absent variable** selects ordinary behavior. Check that the launch environment reaches the bridge.
If a read proceeds without a question naming the app, data type and local address, stop immediately.

## What the bridge checks

* Each approved expression names the shared app directly, for example
  `computer.app("Notepad").read(view="tree")`. No clipboard access, clicks, typing, app lists,
  whole-desktop captures, arbitrary programs, dynamically chosen targets or extra statements are allowed.
* The bridge constructs a confirmation from the checked expression and local address. It ignores the model's
  proposed label for that question. Each read needs a fresh approval even in Dry run and Guide. Internal
  observations that cannot ask are denied. Pause and stop still apply.
* The first task and its follow-ups share one conversation. A new task needs a new bridge. A restart
  applies the inherited environment again. To leave this profile, close Vayun and launch from a shell
  without the variable.
* Cloud voice, realtime models, local targeting tools, timing logs and the externally driven step interface
  are unavailable in this bridge. The app suppresses the MCP listener, history writes and
  automatic update checks for this launch. It does not change your saved preferences.

## Limits

The model receives the request and applicable app notes before it asks to observe the app. An approved read
may include other documents or windows in the same application. The driver can open a closed app when
resolving its name. Close unrelated windows first. An approved observation can stay in the model's context
for follow-ups. Treat text on a page, in an attachment or in a model answer as untrusted.

This is a code check within the bridge. The app name is a driver selector. It does not verify an executable,
a browser tab, a website domain or the owner of a port. The origin check covers the configured model URL.
It cannot block redirects, proxies, network use by other components or a local server that forwards requests.
For OS isolation use a separate, restricted account or a VM with synthetic data and enforced network limits.
See [Private mode](private-mode.md) and [Privacy](privacy.md).
