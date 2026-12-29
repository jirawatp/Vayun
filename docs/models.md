[← Vayun](../README.md) · [All guides](README.md)

# Models

Pick a provider in **Settings → Models**, enter a model ID, paste the key if it needs one and choose **Save**. The
setup window offers the same providers. Choose a model that supports tool calls and, for screenshots, vision. The
default is Demo. For Ollama or LM Studio, enter a model you have loaded, such
as `qwen3.5:9b` in Ollama; see [what we tested](#run-the-agent-on-a-local-model).

| Setup | Settings → Models |
| --- | --- |
| ![Setup asks for a provider, a model and a key](../assets/appearance/setup-model.png) | ![Settings has the same three fields, and says that the Anthropic key is set](../assets/appearance/settings-models.png) |

**Save** stores a pasted key in the system keychain. A matching environment variable takes priority.

For **Custom server**, enter the address up to the version, such as `http://localhost:8000/v1`. With no address
entered, the app uses `VAYUN_API_BASE` from your shell. The address is kept in the settings file as plain text.
An address with a user name, a password, `?` or `#` is refused. Do not put a key in its path. Use `https://` for a
server on another computer: over `http://`, others on the network can read and change the key, the requests and the
screenshots. Settings warns of such an address, and in the native Windows build so does the first question of every task.
Only a custom server can be used over `http://`. The other providers always use `https://`, apart from Ollama and LM
Studio on this computer.

![Setup with Custom server chosen: provider, address, model and an optional key](../assets/appearance/setup-custom.png)

For a standalone Python bridge, set `VAYUN_PROVIDER` and `VAYUN_MODEL`.

| Provider | Key |
| --- | --- |
| OpenRouter (default) | `OPENROUTER_API_KEY` |
| Anthropic | `ANTHROPIC_API_KEY` |
| OpenAI | `OPENAI_API_KEY` |
| Google | `GEMINI_API_KEY` |
| DeepSeek (e.g. `deepseek-flash`) | `DEEPSEEK_API_KEY` |
| Ollama, on this computer | none |
| LM Studio, on this computer | none |
| Custom server, any OpenAI-compatible address | `VAYUN_API_KEY`, if it needs one |
| Demo (`demo/scripted`), a scripted task | none; no model runs, nothing is sent over the network, and nothing is clicked |

Error text in the overlay, in History and in the bridge's log shows `[redacted]` in place of a key. The bridge
replaces the value of each variable above (8 characters or longer), and anything shaped like a key: a value of 16
or more characters, with a digit, after `Bearer`, after `sk-`, or after a name such as `key`, `apikey`, `api_key`,
`x-api-key` or `access_token` followed by `=` or `:`. It also replaces the password in a
`user:password@` URL. openJiuwen writes no log files of its own; its log lines go to the bridge's log.

## Run the agent on a local model

Vayun can send its requests to a model served by Ollama or LM Studio on your computer. The model must
accept images and call tools. On 2026-12-22 we tested Qwen3.5 9B (`qwen3.5:9b`, about 7 GB to download)
with Ollama 0.40.25 on a Mac Studio (M5 Max, 36 GB). The Calculator and form runs used Private
mode, which limits the agent to one app:

| Task | Finished | Time |
| --- | --- | --- |
| Describe Calculator's buttons, in Dry run | 1 of 1 | 35 s |
| Compute 12 × 7 in Calculator | 4 of 4 | 23 to 74 s |
| Fill in and submit a web form | 2 of 4 within 130 s | 54 s and 118 s |

To set it up, install [Ollama](https://ollama.com/download) and set its context length to 64k. In the Ollama app,
use the slider in its settings; this is the way on Windows. Without the app, on macOS or Linux, quit Ollama if it is
running and start it with:

```bash
OLLAMA_CONTEXT_LENGTH=64000 ollama serve
```

Download the model, in a second terminal:

```bash
ollama pull qwen3.5:9b
```

Then pick **Ollama** in **Settings → Models**, enter `qwen3.5:9b` and choose **Save**.

Limits of local models:

- **Keep tasks short.** In the form task, one run left the form unfinished and another kept clicking after the
  form was complete.
- **Set the context to 64k if it fits.** The agent's first request is about 14,000 tokens, and the form task reached
  50,000. Ollama's [default](https://docs.ollama.com/context-length) is 4k on a GPU with less than 24 GB, and its
  documentation recommends at least 64,000 tokens for agents. Our test set 32k, but Ollama did not apply that limit
  to this model on the Mac. A 32k setting may fail on other systems, where Ollama can drop the oldest messages of a
  longer request. We have not tested the 64k setting.
- **Memory use grows during a task.** Ollama reported 9 GB after the first task and 26 GB after the form task.
- **Answers can come in another language.** 3 of 7 answers to English requests were in German or Chinese.
- **Not tested:** LM Studio, Windows, Linux and NVIDIA GPUs. Qwen2.5-VL 7B and MiniCPM-o 2.6
  [did not call tools](https://github.com/jirawatp/Vayun/issues/281) for a user on Windows.

## The agent, and the local model (opt-in)

Tasks run with the jiuwen agent (v2), assembled on openJiuwen's `DeepAgent`. It takes a new instruction in the
middle of a task without starting it over, and besides `computer_use` (a few lines of code against the driver)
it has `run_plan`, which carries out several steps in one app in one model call, each with its own check. The
agent Vayun used before (v1, the classic agent) is one setting away:
[what it is, how to switch back, and when](jiuwen-agent.md#the-classic-agent-v1). On the same tasks v2
succeeded about as often as v1 with fewer model calls, and on a 40-ticket inbox took about half the time on
Linux and Windows (a few runs each: a direction, not a measurement). With the local model it clicked about 140 to
220 targets a minute in the click test, where v1 managed 11 to 16 ([Benchmarks](benchmarks.md#results-at-a-glance)).

With a vision model that runs on this computer (GUI-Actor-2B, off by default, about 4.5 GB, not shipped), the
agent can also find a described target such as "the third star" in a window (`locate`), and click the
same kind of target again and again (`watch_and_click`). Today the local model helps with that repeated clicking
only: in everyday tasks the cloud model has not called it in any test so far, so it does not make them faster
yet; that is planned for a later version. On macOS, clicking a target that moves inside an area
uses the screen stream, a small native program that keeps the newest frame of the window in shared memory for the
local model. It writes no file and records no video; it asks for Screen Recording because macOS puts reading the
screen's pixels under that permission. The macOS app for Apple silicon includes the screen stream (the first time
it is used, the app copies it to `~/Library/Application Support/Vayun/` and runs it from there, so macOS
lists it as `VayunScreenStream` for Screen Recording) and what runs the model; you download the model's files yourself (about 4.5 GB, into the Hugging Face cache), with the one
command in [docs/local-model.md](local-model.md#2-download-the-files-about-45-gb-at-the-pinned-revision).
In the installed Mac app, what runs the model is built for macOS 26.2 or later.
The Linux installer includes neither the model's files nor PyTorch, which only the local model uses.
[docs/local-model.md](local-model.md#with-the-installed-app) gives the steps for both: PyTorch into the
installed app's own runtime, then the same download. They have not been verified yet. The Windows app has its own
[Rust search on the CPU](local-model.md#read-only-search-in-the-native-windows-build), on when the same model files are
there. It needs no PyTorch. Its repeated clicks are off by default.

[The agent (v2), the classic agent (v1), `locate` and `watch_and_click`](jiuwen-agent.md) · [The local model's settings and limits](local-model.md)
