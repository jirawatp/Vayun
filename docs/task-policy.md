# One read-only task with a local model

Use this optional Vayun policy to ask about an app without giving the model permission to edit it.
It restricts a single bridge process to one task, one Private app, one local model address and the types of
observation you choose. On Windows x64 the app itself applies it, for as long as it runs. The default Demo stays
scripted. It uses no model and performs no real reads.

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
`/v1`: Ollama, LM Studio, or a server of your own under **Custom**. A mismatch, malformed policy, repeated JSON field or unknown option blocks the real agent.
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

## On Windows x64

The app without Python keeps the same limits, with these differences.

* The model asks with one JSON call, for example
  `{"action":{"version":1,"kind":"read","app":"Notepad","view":"tree"}}`. Anything else is refused and never asked.
  After three calls in a row that gave it nothing, the request ends.
* Before the first request goes to the model, a question names the model, its address and what goes along: the
  request, earlier requests and answers of this task, the last approved text and picture, and saved notes for this
  app. Every follow-up asks this again.
* The app must be in front. If another window is, the task pauses, and after **Resume** it asks for the read again.
  A read opens no app.
* `tree` sends the names, values and places of the controls that the app reports, without the values of password
  fields and with known kinds of keys taken out. Text recognized in a picture is not sent under `tree`. With **Visible
  pixels only** on, no control is asked for its text, so only `image` works.
* If you say no to a read, the model hears that and answers from what it has. No to the first question stops the task.
* In Act your mouse or keyboard always pauses this task, whatever the setting for that says. It does not pause a Guide
  or a Dry run, as with every other task.
* After you stop a task, only a restart of Vayun allows a new one. The same is true if the worker was replaced, for
  example because you chose another model.
* Voice conversations and dictation are off while the variable is set.

## Limits

The model receives the request and applicable app notes before it asks to observe the app. An approved read
may include other documents or windows in the same application. In the bridge the driver can open a closed app when
resolving its name. Close unrelated windows first. An approved observation can stay in the model's context
for follow-ups. Treat text on a page, in an attachment or in a model answer as untrusted.

This is a code check within the bridge. The app name is a driver selector. It does not verify an executable,
a browser tab, a website domain or the owner of a port. The origin check covers the configured model URL.
It cannot block redirects, proxies, network use by other components or a local server that forwards requests.
For OS isolation use a separate, restricted account or a VM with synthetic data and enforced network limits.
See [Private mode](private-mode.md) and [Privacy](privacy.md).
