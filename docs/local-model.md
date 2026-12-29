[← Vayun](../README.md) · [All guides](README.md)

# The local model (`locate`, `watch_and_click`)

The Windows app and the other systems use different programs for this. The sections before
[Compatibility runtime](#compatibility-runtime) are about the Windows app: a Rust implementation on the CPU. `locate`
is on when you put the reviewed model files on this PC. `watch_and_click` with both its modes has a switch of its own.
That section and the rest are about the Python bridge that the macOS and Linux apps use.

## Which task models see the window in the Windows app

A task model on this PC and one that runs elsewhere both get the picture of a window you approved,
each after its own question:

- **Ollama or LM Studio** gets it on this PC only, for a model that is known to accept images.
  `VAYUN_LOCAL_VISUAL_AGENT` changes that for these models, and for no other. Any other local model gets the
  controls of the window [as text](privacy.md#text-of-a-window-for-models-without-pictures).
- **A hosted model, a server of your own, Qwen Omni or Streaming** gets it over the network, or
  on this PC if your server runs here. `VAYUN_HOSTED_PICTURES=0` keeps it to short captions.
  See [what goes there](privacy.md#window-pictures-for-hosted-models).

With each picture goes a list of the [controls in that window](privacy.md#controls-that-go-with-a-picture), and the
model can name one by its number.

Both work in one background window and with the one app of [Private mode](private-mode.md) as well, with pictures
or with that text. With `VAYUN_WINDOW_CONTROLS=0` a model gets neither that text nor the controls beside a picture.
Then background work needs one that accepts images.

The search below is another thing. Its model runs inside Vayun and sends no picture anywhere. The search and its
clicks look at pictures alone and never ask an app for its controls, so they work the same with
[Visible pixels only](using.md#visible-pixels-only-windows) on.

## Read-only search in the native Windows build

In the Windows app (built with `native-runtime`), a typed request such as
`/locate Notes | Save as` asks for a **possible position only** in one
foreground window. Use the exact application display name, a single
separator with spaces and one short description. The user approves
processing and then capture. A pause, changed settings or an interrupted
lookup discards the request. No click follows. Start a new task to repeat
the search. The command is reserved even when the feature is disabled.

This experimental CPU implementation uses Rust for the [pinned
GUI-Actor configuration](https://huggingface.co/microsoft/GUI-Actor-2B-Qwen2-VL/blob/8f87b366d004425a9823502553e2097c71116ece/config.json),
including [Qwen2-VL](https://huggingface.co/docs/transformers/en/model_doc/qwen2_vl)
image and language layers, the attention pointer and a second crop of the
same approved frame when needed. No provider or interpreter runs the search.
Synthetic offline tests cover the search stages and approval flow. Real model agreement and
completion within the 240-second search deadline remain unverified.

- Use Act with Ollama or LM Studio selected, without a task policy, Private
  mode or **Send input directly to controls**. The microphone and any voice
  conversation have to be off, because these requests take typed words only.
  Use a new task with no follow-up context, and leave
  `VAYUN_LOCAL_VISUAL_AGENT` unset or at `1`. No other variable is needed.
  `VAYUN_NATIVE_LOCATOR=0` turns the search off.
- Point `VAYUN_LOCATE_WEIGHTS` at an existing folder of the 11 pinned files
  on a fixed disk. Without it the search checks the pinned snapshot path
  under `HF_HUB_CACHE`, `HF_HOME/hub` or the default user cache. Symlinks,
  other reparse points, placeholders, network paths and device aliases
  are rejected. A cache using file links needs a folder of regular files.
  There is no automatic download. Without the files the command says so and ends.
  `VAYUN_LOCATE=off` disables the search too.
- With `VAYUN_NATIVE_LOCATOR=1` a fresh local visual Act task may ask for a
  position before it saw any window, for example for “Where is Save as in Notes?”.
  Without the variable a task begins with a look at its app, and the model has the
  [tool](#the-tools-in-the-middle-of-a-task-in-the-native-windows-build) from then on.
  This path starts with the usual approval to send the task text to the
  selected local service. Its first answer may propose one search. Both
  the application and the description must be separate literal parts of
  the goal. Check them in the next prompt. Approving that prompt and the
  image prompt permits one local search, subject to the original planner
  deadline. The planner cannot see this image or resume after the search.
  This option is unavailable with saved notes in the request, a recap or
  steering. Unlike the explicit command, an ordinary task keeps its normal
  history setting.
- For a longer request such as “Find Save as in Notes and explain it”,
  the same local planner may instead propose `locate_for_plan`.
  After the processing and capture prompts, a third prompt shows the
  estimate and the local model. Approve it to send that position,
  the app, the description and your request for a single planning step.
  The model can answer or ask to read the same app again. Any read
  requires fresh approval and a new image. The estimate cannot authorize
  input. Declining ends the attempt. The explicit `/locate` command
  and a terminal position search have no return step.
- With `--doctor`, opt into `VAYUN_VERIFY_LOCATOR=metadata` or
  `VAYUN_VERIFY_LOCATOR=sha256` for offline diagnostics. Never interpret
  file verification as a successful model run.
- This route supports one opaque RGB window image and at least four merged
  image tokens. The default minimum score is 0.1. The threshold may be
  raised to 1 using `VAYUN_LOCATE_MIN_SCORE`. Ambiguous or low-score results,
  invalid grids and failed refinements yield no point.

### Single verified click in the native Windows build

With all the same local Act requirements, add
`VAYUN_NATIVE_LOCATOR_CLICK=1` and type `/locate-click Notes | Save as`
for a single left click. Approve local processing, the mouse-capable
driver and first capture, a verification capture, then the click with
its target, the text that was read at the found place and the image and
screen coordinates. That question warns if the text or the target is
about something like paying, sending or deleting. The final approval
includes one more capture immediately before the click. The point expires 15 seconds
after verification starts. A changed image, even a blinking caret,
can stop this attempt. There is no retry. The ordinary model, MCP,
voice and follow-ups cannot request this click.

### Repeated clicks in the native Windows build

Start with the same local Act profile and verified model files used for
`/locate`. Set `VAYUN_NATIVE_WATCH_AND_CLICK=1` separately. A single-click
opt-in grants no permission to repeat a click. Type the following in
the bar, adjusting the example to match your foreground app.

```text
/watch_and_click {"app":"Notes","target":"Save","max_clicks":2,"max_seconds":10}
```

The default limits are 600 clicks and 30 seconds. Positive integers are
capped at 1,000 and 120 respectively. The first limit reached ends the run.
The optional `"region":[left,top,right,bottom]` uses image pixels and
exclusive right and bottom edges. Each side must span at least 112 pixels.
The whole box must fit within the image and cover at most 60% of it.
A region allows the match to move within the approved area. Omitting it
binds the run to the original control and its surroundings.

The first two prompts ask for the local search and for a foreground
capture with a mouse-capable driver. The last prompt also shows the text
that was read on the found control, and warns if it is about something like
paying, sending or deleting. Check that text, the app, the proposed point,
the target and both limits before approving. This
approval covers repeated local captures, pointer movement and left
clicks. Every click needs fresh matching and a final unchanged capture.
Vayun waits at least 200 ms between clicks. Take over the mouse or
keyboard, or use Stop, to cancel. An uncertain outcome is never retried.

With `VAYUN_NATIVE_LOCATOR=1` as well, the local visual planner can propose the same bounded run
on the first turn for a literal instruction such as
`Repeatedly click "Save" in "Notes" up to 2 times for 10 seconds` or
`คลิก "Save" ซ้ำใน "Notes" ไม่เกิน 2 ครั้ง ภายใน 10 วินาที`.
The app, target and limits must match. Only the direct command can
supply a region. Planning ends before the three approvals. MCP,
voice, follow-ups and remote models cannot open this route. The model
can propose the same as [a tool in the middle of a task](#the-tools-in-the-middle-of-a-task-in-the-native-windows-build).

**With a region this is the area mode.** It clicks blocks without text that look like the first one, in the same colour
and about the same size, wherever they show inside the area. The rules are those of the
[area mode](#the-two-modes) below, written again in Rust:

- The area takes at least 112 px each way, at most 60% of the window and at most 90% of its width or height, and
  stays clear of the window's own buttons in the upper right corner.
- The last question shows a picture of the area with its outline and the first target, and the words that
  were read inside it. Without that picture there is no question. Allow needs the panel, so that you see it.
- After your yes the overlay steps aside, shows only the pill and holds Esc as the stop key. If it does not say so
  within a second, nothing is clicked.
- No click goes out more than 0.6 s after its picture was taken, and clicks are at least 0.1 s apart.
- It ends when you touch the mouse or keyboard, with Esc, when another app comes in front, when the window, its title,
  its size, the part around the area or the words inside the area change, when something covers the area, after 3 s or 15
  pictures without a target, after 3 clicks in a row that changed nothing, and at your limits. The task then says why.
- Its pictures come from a second process of `vayun.exe` that keeps the newest frame of the window in memory. It starts
  after your yes, ends with the run, and has no environment settings of yours. Without it Vayun asks the driver
  for each picture, as the Python bridge did.
- The local model points at the first target. A single block of that colour in the area needs no model after that.
  With several, the model has to choose, which takes far too long on the CPU: the run then ends with "the pictures were
  too old to click on".

### The tools in the middle of a task in the native Windows build

With the pinned files on this PC the task model can propose `locate` while a task runs, and with
`VAYUN_NATIVE_WATCH_AND_CLICK=1` also `watch_and_click` in both modes. The model that hears of them is the one of
the bar, here or hosted, in Act mode, when it gets pictures of the window in front. The task may be typed or spoken.
In [Private mode](private-mode.md) both tools stay with the app you picked.
It may name only the app of the picture it just saw. The answer goes back to it, and the task goes on.

| Question | What it covers |
| --- | --- |
| Search | Names the task model, the target, the app and the region. GUI-Actor on this PC may look for it |
| Capture | One picture of the window in front for the search. It stays on this PC |
| `locate`: send the answer | Shows the exact text that would go to the task model: the point, the score and the text at that place |
| `watch_and_click`: the run | The agreement of the command above. It adds that the task model is told how many clicks were sent and why they ended |

The answer has a point as this model counts points, how sure the search is, and what text is there. A
search that found nothing says so and has no question of its own, since it holds nothing from the window.
Neither says anything about other windows. Then Vayun asks to read the app again, with the usual question, and the task
model goes on from the answer and that read.
"No" to any of these questions ends the task, as with any other step. A pause or your own input
during the run ends the run. After **Resume** the task model hears what was sent, and the run is not repeated.

With **Approve confirmations by voice** a spoken yes counts for these questions as for any other. The questions name
what is on your screen, so each has to be read in the panel first, and the one about an area counts only after
its picture was shown there.

The tools are not offered for a Background task, with **Send input directly to controls**, in Guide, Dry
run or Demo, with the classic agent, under a task policy and to MCP clients. The Python bridge offered `locate` the
same way, with the files and a backend and no switch. It never offered `watch_and_click` with a model on the CPU,
which is why that has one here.

## Compatibility runtime

The agent (v2, the default) can find a described target ("the third star") in an
app's window with a vision model that runs on this machine: GUI-Actor-2B
(`microsoft/GUI-Actor-2B-Qwen2-VL`). The bridge offers the `locate` tool only when a backend for
that model is installed here. Otherwise it offers nothing extra, and the agent works from the
app's tree as before. Where it can also stop for your mouse and keyboard, the same model drives
`watch_and_click`, repeated clicking on one control or inside an area you agree to (see
[below](#watch_and_click-repeated-clicking-off-by-default)); it needs nothing more to download.

**What it does today.** It speeds up one kind of work: repeated clicking (`watch_and_click`), as in the click
test in [Benchmarks](benchmarks.md#blue-square-click-benchmark). In everyday tasks the cloud model has not called
`locate` or `watch_and_click` in any qa/demo run so far (macOS, Windows, Linux), so loading the local model did
not change them; making everyday tasks use it is planned for a later version.

The bridge never downloads the model. To use it, you need two things: a backend that runs the model (on
Linux, PyTorch), and the model's files. Only the local model uses PyTorch, so the steps for both
are together below.

## With the installed app

No installer includes the model's files. The macOS app for Apple silicon and the Windows app include a program that
runs the model. On Linux, add it to the runtime that came with the app, not to a checkout's `bridge/.venv`:

| Installed app | Runtime | Steps |
| --- | --- | --- |
| macOS 26.2 or later, Apple silicon (the DMG) | inside the app, with the MLX backend | only [step 2](#2-download-the-files-about-45-gb-at-the-pinned-revision) |
| Windows (`build-exe.ps1`'s installer, installed for the current user) | inside `vayun.exe`, on the CPU | [step 2](#2-download-the-files-about-45-gb-at-the-pinned-revision), then the [Windows opt-ins](#read-only-search-in-the-native-windows-build) |
| Linux (`build-linux.sh`'s `.deb`) | `/usr/lib/Vayun/bridge/runtime/bin/python3` | PyTorch as below (installed and found without a GPU; not run with an NVIDIA card), then step 2 |

**Windows.** The app holds no Python, so it does not use PyTorch or an NVIDIA card. The Rust search runs on the CPU and
reads the same 11 pinned files. It wants regular files on a fixed disk, not links: see `VAYUN_LOCATE_WEIGHTS`
[above](#read-only-search-in-the-native-windows-build). How long it takes on a real machine has not been measured.

If you added PyTorch to an earlier version of the installed app (into `%LOCALAPPDATA%\Vayun\bridge\runtime`), an
update removes it together with that Python, because nothing uses them any more. They were about 4.3 GB. The model's
files from step 2 stay in the Hugging Face cache, and the Rust search can use them.

The Windows numbers in [Benchmarks](benchmarks.md) are from an app of December 2026 that still had Python, with
`torch==2.11.0+cu128`, `torchvision==0.26.0+cu128`, `transformers==5.27.1` and `safetensors==0.8.0` added, on Windows
Server 2025 with an NVIDIA A100. They do not describe the Rust search.

**Linux, with an NVIDIA card.** By analogy with an earlier Windows app, where the same versions were run. `cu128` is the
CUDA 12.8 build. For another card or driver, take the index URL from pytorch.org and keep `torch` and `torchvision`
from the same one.

```bash
sudo uv pip install --python /usr/lib/Vayun/bridge/runtime/bin/python3 --break-system-packages --extra-index-url https://download.pytorch.org/whl/cu128 --index-strategy unsafe-best-match "torch==2.11.0+cu128" "torchvision==0.26.0+cu128" "transformers==5.27.1" "safetensors==0.8.0"
```

This command, with an NVIDIA card, has not been run. What was checked, on 2026-12-18, is the same install without
a GPU: an arm64 Ubuntu 24.04.5 virtual machine, the `.deb` built from main `7c8f066`, and the CPU index
(`--index-url https://download.pytorch.org/whl/cpu --extra-index-url https://pypi.org/simple`, with the same
versions). It installed `torch 2.11.0+cpu` into the app's runtime in about a minute, and `/usr/lib/Vayun`
grew from 701 MB to 1.4 GB. The bridge then found PyTorch and said why it does not offer `locate` (no GPU; on the
CPU only with `VAYUN_LOCATE_DEVICE=cpu`). The model was not downloaded or run there.

The runtime is under `/usr`, so this writes files that the package manager does not know about. In that check,
`sudo apt install --reinstall` of the same `.deb` kept them, and `sudo apt remove open-skydive` left them behind:
689 MB in `/usr/lib/Vayun/bridge`. Delete that folder by hand after removing the package
(`sudo rm -rf /usr/lib/Vayun`). An upgrade to a newer version has not been checked. A checkout with
`bridge/.venv` (step 1) is still the tested way to run the model on Linux.

The PyTorch backend still needs the model's files from step 2; step 3 says what the bridge
checks. The rest of this page applies to the installed macOS and Linux apps too.

## 1. Install a backend into the bridge's environment (in a checkout)

Neither is installed by default. Pick one:

| Machine | Backend | Install |
| --- | --- | --- |
| Apple silicon | MLX | `uv pip install --python bridge/.venv -e "bridge[local-mlx]"` |
| Linux or Windows with an NVIDIA card | PyTorch on CUDA | install the CUDA build of `torch` and `torchvision` for the machine, together (pytorch.org gives the command), then `uv pip install --python bridge/.venv -e "bridge[local-torch]"` |
| Any other (CPU only) | PyTorch on the CPU, only when `VAYUN_LOCATE_DEVICE=cpu` is set: about 1.9 s a frame on a 24-thread Xeon, so it is not offered unasked | the CPU build of `torch` and `torchvision`, then the same `local-torch` extra |

With both installed, MLX is used; `VAYUN_LOCATE_BACKEND=torch` picks PyTorch.

What it takes on disk, besides the model's files (step 2), measured in a fresh Python 3.12 environment
on an Apple silicon Mac: `local-mlx` about 780 MB (69 packages: mlx and mlx-metal, mlx-vlm,
transformers, datasets, scipy and what they need); `local-torch` about 770 MB with the macOS build of
torch. A CUDA build of torch on Linux or Windows is several GB more (not measured here).

**The macOS app for Apple silicon** (`scripts/build-dmg.sh`, the DMG on the Releases page) includes the MLX
backend in its runtime, and the screen stream helper that `watch_and_click`'s area mode reads frames from
(below). It does not include the model's files: download them as in step 2, and the installed app finds
them in the same place. The bundled backend (MLX) is built for macOS
26.2 or later and has not been run on an older version. The `--universal` and `build-linux.sh` installers bundle no
backend, so they do not offer `locate` until one is added to their runtime: see
[With the installed app](#with-the-installed-app).

Install `torchvision` from the same place as `torch`: the model's processor needs it, and a
`torchvision` from elsewhere can replace your `torch` with another build. PyTorch needs
transformers 5.27.1 or later, before 6: the model has run with the real weights on 5.27.1 only
(openJiuwen asks for 4.52.4 or later, so an agent install may bring an older one; upgrade it).
Another version makes the backend unavailable, with that reason.

## 2. Download the files (about 4.5 GB), at the pinned revision

```bash
hf download microsoft/GUI-Actor-2B-Qwen2-VL "model.safetensors" "config.json" "generation_config.json" "preprocessor_config.json" "chat_template.json" "tokenizer.json" "tokenizer_config.json" "vocab.json" "merges.txt" "added_tokens.json" "special_tokens_map.json" --revision 8f87b366d004425a9823502553e2097c71116ece
```

`hf` comes with `huggingface_hub` (older versions call it `huggingface-cli download`); without it,
`uvx --from huggingface_hub hf download …` runs it once without installing anything. Name the files as above, not after `--include`: with `--include`, `hf` 2.x
takes the first name as the pattern and the rest as files, and skips `model.safetensors`. The files go
to the Hugging Face cache (`~/.cache/huggingface/hub`, or `HF_HUB_CACHE` / `HF_HOME`), where the
bridge looks for them. Both backends use these same files.

Without them, `locate` is not offered, and the bridge's log says so when the agent starts:
"locate is not offered: the model's files are not on this machine (missing …); download them (about
4.5 GB) as docs/local-model.md says: …", with a link to this step. The command above is what fetches
them; nothing else changes.

| What | Where | Size |
| --- | --- | --- |
| The 11 files above, revision `8f87b366` | `~/.cache/huggingface/hub/models--microsoft--GUI-Actor-2B-Qwen2-VL/snapshots/8f87b366…/` (what `hf download` makes), or any folder named by `VAYUN_LOCATE_WEIGHTS` | about 4.5 GB, almost all `model.safetensors` |

### Licences

- **The model's weights**, `microsoft/GUI-Actor-2B-Qwen2-VL` at revision `8f87b366`: MIT, as its
  model card's metadata states (the repository has no licence file of its own). It is fine-tuned
  from `Qwen/Qwen2-VL-2B-Instruct`, which is under the Apache License 2.0 (its repository's
  `LICENSE`, "Copyright 2024 Alibaba Cloud"); the base's terms apply to what is derived from it.
  You download the weights yourself; Vayun does not redistribute them.
- **The code**: the pointer head and its scoring in `bridge/openskydive_bridge/gui_actor.py`,
  `gui_actor_mlx.py` and `gui_actor_torch.py` are adapted from GUI-Actor
  (https://github.com/microsoft/GUI-Actor), Copyright (c) 2025 Microsoft, MIT License. Each file
  says so, and `scripts/adapted-code.json` lists them, so every installer's
  `THIRD_PARTY_LICENSES.txt` carries the notice and the MIT text.
- **The backends' packages** (mlx-vlm, torch, transformers and the rest) keep their own licences.
  The macOS app for Apple silicon bundles the MLX backend's packages, so its `THIRD_PARTY_LICENSES.txt`
  lists them (the licence collection covered them with no new override). The other installers do not
  bundle a backend; one you install yourself is not in their `THIRD_PARTY_LICENSES.txt`.

## 3. What the bridge checks

- **When the agent starts**: that the 11 files are there with their pinned sizes. Nothing is read.
- **When the model loads**: the SHA-256 of each file's content, against the list in
  `bridge/openskydive_bridge/locate_weights.py` (`MANIFEST`), whether the file is a link into the
  cache or a plain file. Hashing the 4.5 GB takes about 2 s; the result is kept per file (by its
  path, size and modification time) in `~/.cache/vayun/locate/verified.json`, so later loads
  skip it until a file changes.
- Then it links exactly those files into `~/.cache/vayun/locate/staged/<revision>/` and
  loads from there, so no other file next to them is read.

Files that fail the check are not loaded, and `locate` answers "not available". The reason goes only to the bridge's log,
because it can name this computer's folders.

The check is against the wrong files: another revision, a partial download, a file put in the
wrong place. It is not protection against someone who can write to your files: they can also
change the record of checked files, or swap a file between the check and the load.

To check a file by hand:

```bash
shasum -a 256 ~/.cache/huggingface/hub/models--microsoft--GUI-Actor-2B-Qwen2-VL/snapshots/8f87b366d004425a9823502553e2097c71116ece/model.safetensors
```

It must print `63c798ba4fe73c9a92c4d15fa58ca9739774d83bfcd7911d5d2c58310fbd9146`.

## 4. Check that it is on

Restart Vayun first: the agent looks for the model when it is built, which happens when the app opens.

Settings → Models says, under "Fast local model", whether `locate` and `watch_and_click` are on and, if not,
why not. `vayun --doctor` prints the same line (`local_model`; see [Check your setup](setup-check.md)).
Both run the checks below without loading the model, and both take a few seconds (Settings keeps the answer
for a minute). "On" means the tools are offered: the model loads at its first use.

From the checkout, with the same environment variables the app has:

```bash
cd bridge && .venv/bin/python -c "import os; from openskydive_bridge.locate_model import choose, Unavailable; b = choose(os.environ); print('locate is not offered: ' + b.reason if isinstance(b, Unavailable) else 'locate is offered')"
```

It checks what the agent checks when it starts (a backend, the 11 files with their sizes, the settings below)
and loads nothing. "locate is offered" means the agent (v2, the default; v1 has no local model, see [the classic agent](jiuwen-agent.md#the-classic-agent-v1)) offers the tool;
otherwise the line gives the reason, the same line the bridge's log has when the agent starts. A file that
fails its SHA-256 check is only found at the first call, which then answers "not available" (the reason is in the bridge's log).
It does not say whether `watch_and_click` is offered: that needs more (see "Turning it on" below), and the
bridge's log says it when the agent starts.

## Settings

| Variable | Effect |
| --- | --- |
| `VAYUN_LOCATE=off` | Never offer `locate`, nor `watch_and_click`. |
| `VAYUN_LOCATE_BACKEND=mlx\|torch` | Use this backend (default: MLX where it can run, else PyTorch). |
| `VAYUN_LOCATE_WEIGHTS=<folder>` | Read the files from this folder instead of the cache. They must be the pinned ones. |
| `VAYUN_LOCATE_PRELOAD=1` | Load the model in the background when the first task starts. The agent is then also built at that task, not when the app opens. Off by default: the model then loads at the first `locate` call, which takes several seconds. |
| `VAYUN_MODEL_TIMING=1` | For measuring only (MLX): each look's time is split into the wait for the model's thread and its stages (`model_parts` in the run log: `queue`, `prep`, `vision`, `language`, `head`). It forces MLX's work at each stage, so a look may take a little longer. Off by default: nothing is timed or forced. |
| `VAYUN_LOCATE_DEVICE=cuda\|cuda:N\|mps\|cpu` | PyTorch only. Default: CUDA, then MPS, the first that is there; the CPU only when named (`cpu`), since a frame takes seconds there. A named device that is not there makes `locate` unavailable. |
| `VAYUN_LOCATE_DTYPE=float32\|float16\|bfloat16` | PyTorch only. Default: bfloat16 on CUDA cards that support it, else float16; float16 on MPS; float32 on the CPU. |
| `VAYUN_LOCATE_THREADS=<n>` | PyTorch only: at most this many CPU threads. |

## What the tools answer

`locate` gives a candidate, not a finding: the model points at what looks most like the
description even when it is not there, and its score does not tell (on two machines, targets
that were not there scored 0.65 to 0.92, as high as those that were). So the answer also says what
text the picture shows under the point (the driver's text recognition: macOS Vision, Windows
OCR; on Linux the bridge's own, RapidOCR, when installed: see below), for the agent's model to judge,
or that it could not check (no text there, or no text recognition, as on Linux without RapidOCR). With no text right under the point, the nearest line within 24 px is
given with its distance: the model's point often lands on a button's edge.

Only a score below 0.1 (`VAYUN_LOCATE_MIN_SCORE`) is answered "not found": that is a picture
where nothing stands out. Any other point is a candidate. Near a given floor, devices answer
differently: the same absent target scored 0.48 on a Linux GPU and 0.57 on a Windows CPU. For a
small target in a large window, give `region` around where it should be: in a 1944x1215 picture a
22 px target was hit 17 times in 100 in the whole picture, 99 in 100 with a region (desktop run of 2026-12-16). Below 0.5 and
without a region, the answer suggests looking again with one around the candidate. A "not found"
gives no point at all, not even the model's guess.

A call takes about 1 s once the model is loaded: one read of the window's picture, the model, and
a second read with text recognition for the check. Nothing in it waits for ever: the picture read
gives up after 10 s, keeping the point after 10 s, the check after 15 s (the candidate is then
given unchecked), and the model after 60 s (300 s on the call that also loads it). The model's
thread cannot be stopped, by its limit or by a stop, so until it ends later calls answer "Not available: the
local model is still working on an earlier picture that took too long" rather than run beside it. A check
that fails or runs out of time is said ("Not checked: the window could not be read again."), and the answer
then gives the point as numbers only, without the kept name (`osd_locate_N`): a driver call cut off by its
limit resets the driver, which drops the names it keeps.

## `watch_and_click`: repeated clicking (off by default)

`watch_and_click` clicks the same kind of target again and again, with the real mouse: a counter's
button, a Next button that stays put, or a game's lit cell inside an area you agree to. It is the
only local tool that holds your mouse for a stretch of clicks.

### Turning it on

There is no switch of its own. It comes with `locate`, on the same model and the same files (nothing
more to download), and is offered when all of these hold:

- `locate` is offered (the v2 agent, a backend and the files: sections 1 to 4 above).
  `VAYUN_LOCATE=off` turns both off.
- The model is not on the CPU: with `VAYUN_LOCATE_DEVICE=cpu` it is not offered (a picture is
  about 2 s old before the model answers).
- The window's text can be read: the driver's text recognition on macOS and Windows. On Linux the driver
  has none; the bridge reads it itself with RapidOCR, when the `local-ocr` extra is installed:
  `uv pip install --python bridge/.venv -e "bridge[local-ocr]"` (RapidOCR with ONNX Runtime on the CPU and
  OpenCV; its models come inside the package, so nothing is downloaded when it runs).
  Without it the log says "watch_and_click is not offered: the driver has no text recognition here, and
  RapidOCR is not installed …". A recognition that fails or takes over 10 s fails the look that needed
  it (the loop ends), never reads as a window without words.
- The desktop's idle time can be read, so that it can stop when you use the mouse or keyboard.

Its area mode (`region`) also needs:

- the app in front to be readable (macOS; Windows: the foreground window's process; Linux under X11:
  the active window's `_NET_WM_PID`);
- the pointer and the input by kind to be readable (macOS; Windows: the pointer and the left button;
  Linux under X11: the pointer and the left button, and keys, the wheel and the other buttons by XInput2);
- an overlay that shows the question's picture. This app's overlay says so with every task (`ui:
  ["confirm_picture"]`); a task started without it (`qa/live/bridge_task.py`, an older overlay) gets
  "Not run: the overlay in use cannot show the area's picture".

The bridge's log says which when the agent starts: "watch_and_click is not offered: …" with the
reason, or "watch_and_click is offered without `region`: …".

Limits for both modes: `max_seconds` (default 30, at most 120) and `max_clicks` (default 600, at most
1000), and a `target` of at most 80 characters.

### The two modes

**Control mode (A): one control, in one place.** `watch_and_click(app, target)`. It looks once (the
window's picture with its text, and the model) and asks you about that control every time it starts,
even with confirmations off, saying what text is under the point. After your yes it takes the control
from a new look, and before every click the control must still be the same: in the same place in the
window, with the same text, the same text beside it, mostly the same window text (numbers aside, so a
counter may count), and the same look. If anything differs it stops and says what. It does not follow
a target that moves. Clicks are at least 0.2 s apart, and a picture more than 1 s old when the model
answers is read again (twice in a row, and it stops).

**Area mode (B): an area you agree to.** `watch_and_click(app, target, region=[x0, y0, x1, y1])`, for a
target with no text that shows somewhere new each time (a game's lit cell). The area is in the window
picture's pixels: at least 112 px each way, at most 60% of the window and 90% of its width or height,
clear of the window's own close, minimize and zoom buttons. It asks you every time it starts, even
with confirmations off, with a picture of the area (outlined) and the first target (ringed, zoomed
when small), the text inside the area, and how to stop. Then it clicks, again and again, blocks like
the first one it found there: the same colour, about the same size, no text on them. Clicks are at
least 0.1 s apart, and none is sent more than 0.6 s after its picture was asked for.

Every click of either mode goes through the bridge with the agreement: it is not asked about again,
but Private mode, the mode, a pause and your hands still apply. Its clicks are the agent's own input,
so they do not pause the run, and it never brings an app to the front itself (the first click does,
as the question says). The run log keeps the number of clicks, why it stopped and each cycle's times
(for a picture without a target, a reason code such as `text_on_block`); in the area mode each cycle is
its own `watch_cycle` line, written as the cycle ends, and a call stopped from outside (a new
instruction, the app closing) still writes what it did, as `stopped`; not the target's words (only
their length), never the window's text, and never the question's picture.

### How to stop it

| | Control mode | Area mode |
| --- | --- | --- |
| Keyboard | Esc Esc, as for any task | **Esc** (one press; the pill says so while it clicks), or any key |
| Mouse | moving it, or a click | moving it; the wheel, the right or another button, the left button held |
| Overlay | Stop, Pause (⌘P / Ctrl+P in the panel) | none: the pill cannot be clicked while it lets clicks through |
| Remote client | stop, or new work | stop, or new work |
| Another app comes to the front | stops | stops |
| A new instruction, a pause or a stop | ends the agreement for good | ends the agreement for good |
| Limits | `max_seconds`, `max_clicks` | the same, and: no target for 3 s or 15 pictures; 3 clicks in a row that changed nothing |

When it stops for your mouse or keyboard, the run pauses, as for any step.

### What is guaranteed

These hold whatever the model answers, because the bridge checks each click itself, reading the app,
the window and the point from the click's own code:

- **Asked every time it starts**, even with confirmations off. Nothing is read for a click Private mode
  would refuse. The area mode's question is never asked without its picture, and the overlay offers
  Allow only once it has shown the whole picture (when the question is taller than the panel, the panel
  says which way to scroll and offers "Show the rest", which only scrolls, up or down, towards the part
  not yet seen; earlier requests above it fold to two
  lines meanwhile); remote clients get the question without the picture
  or the window's text. The control mode's question does quote the text recognised under the point and
  your target as the model was given it (each cut to 80 characters), and remote clients get that
  question as it is (keys scrubbed, as in everything the bridge sends).
- **Every click lands where you agreed**: in the control mode, inside the control's box (with 8 px
  around it) in the window asked about; in the area mode, inside the area (4 px in from its edge) in
  that window. A click outside, in another window or another app, beyond the number of clicks or past
  the time limit is not run.
- **The window's own close, minimize and zoom buttons are never clicked.**
- **It stops without clicking** when the window's title or size changes (the driver itself refuses a
  click on a window that changed size), and when another app comes to the front. Where the app in front
  cannot be read, the control mode stops after its first click and the area mode is not offered.
- **A pause, a stop or a new instruction ends the agreement**, even one waited out inside a click's
  check; a later click it would have covered is not run.
- **Area mode: nothing is clicked until the overlay has stepped aside.** After your yes the bridge tells
  the app (`hands` busy) and waits up to 1 s for its answer that the bar lets clicks through, holds Esc
  as the stop key and shows only the pill. No answer, or a no: not one click. On every way it ends the
  bridge says `hands` free and the bar takes clicks again; the app also puts it back by itself 5 s after
  the agreement's end (300 s at most, timed on a clock that setting the time does not move), when the
  bridge exits, and when the task ends, fails, pauses or asks a question. Esc then puts the bar back and
  tells the bridge to stop from the app itself, without waiting for the overlay's page. A task another agent
  started over MCP gets no area agreement.
- **Area mode: at most one click after your input begins.** Your input is told from its own clicks by
  kind, checked before each look, before the model, before the bridge is asked and just before the
  click: the pointer by where it is, keys, the wheel and the other buttons by their own idle time
  (macOS), the left button held down, and the desktop's idle time. Input that begins just after the last
  check lets that one click go; it stops at the next check. Not covered: see the limits below (a short
  left click where the pointer already is; on Windows, keys, the wheel and other buttons).

### What is best effort

- **Whether it clicks the thing you mean.** The model gives its best candidate even when the target is
  not there (see `locate` above); the question says so.
- **Control mode:** the same control is told by its place, its text, the text beside it, most of the
  window's text and its look. Rows or dialogs that differ only in their numbers ("Invoice 1043",
  "Invoice 1044") are not told apart; nor is a control whose text, neighbours, window and look stayed
  the same while its meaning changed (the click limit bounds that).
- **Area mode:** each click's block must look like the first one (colour, size, no text), so something
  else in the area that looks the same may be clicked. It stops when the window around the area changes,
  something large comes over the area, or new words show in it; a small pop-up inside the area may not be
  noticed. A line of symbols only (`?`, `✕`, `⚠`, `||`), with no letter or digit, no longer stops it,
  wherever it shows. A line that was there when you agreed, read in its own place with one letter swapped
  for a look-alike (`l`/`i`/`I`/`!`/`|`, `f`/`t`, `c`/`e`, `u`/`v`; "buy a lite" for "Buy a life"), does not
  stop it either, if the line has 6 or more characters and no digit or CJK character; "Buy a lift",
  "Cancel?" or "请关闭电源" still stops it. A real one-letter change between look-alikes in place ("file" to
  "tile", "fill" to "till") is taken for a misreading and does not stop it. Punctuation that recognition
  reads on and off ("Buy a life." for "Buy a life") stops it, on the safe side. As before, numbers in a line are not compared ("Score 12" to
  "Score 13", but also "1 item" to "99 item"), and a line that was there, shown again elsewhere in the
  area, does not stop it.
- **Control mode, your input:** only the desktop's idle time is read, so input right next to one of its
  own clicks is hidden by it. The desktop check allows at most 2 clicks after the first key; a short key
  tap that falls on one of its clicks can go unnoticed.

### Known limits of `watch_and_click`

- **The half second after your yes**: input there is taken for your answer's own (the release of the
  click or key that said yes) when only the desktop's idle time shows it. In the control mode that is
  any input; in the area mode on macOS only a short left click where the pointer already is (the
  pointer, keys, the wheel, the other buttons and a held left button are read by kind); on Windows also
  keys, the wheel and the other buttons. Esc stops the area mode whenever it is pressed.
- **Area mode, small icons**: an icon of a few pixels on a block (under about 1% of it, such as 2x2 px
  on a 32 px block) leaves it even enough to pass as the agreed kind, and it is clicked.
- **Area mode, a look-alike that shows only after your yes**: a block of the same colour and size,
  without text, that appears in the area after the question cannot be told from the target.
- **A window number passing to another window is not verified**: every look and click names the window
  asked about by its number and stops when its title or size changed; whether the driver can give that
  number to another window of the app (after the first closes) has not been checked.

- **Pointer tolerance (area mode) is 0 px until measured on the desktop**: where the driver leaves the
  pointer after a click is not yet measured, so for now any pointer position other than where the last
  click left it counts as yours. If the driver moves the pointer by a pixel after a click, the area mode
  would stop at once, as if you had moved it.
- **Blind spots (area mode)**: a short left click of yours where the pointer already is, with no movement,
  followed at once by its own click; and a movement that starts and ends inside one of its own clicks.
- **Windows gives no idle time by kind of input**: there the area mode reads only the pointer and the left
  button by kind; keys, the wheel and the other buttons are left to the desktop's idle time, so the
  "at most one click" bound does not cover them there.
- **On Windows only the area mode of the earlier Python version has run on a real machine** (Windows Server 2025 with an NVIDIA A100, through
  the app, from a checkout and as an installed app, 2026-12-18): the app in front, the pointer and the overlay
  stepping aside worked there. The control mode and Windows text recognition have not been checked on a real
  machine.
- **Area mode speed on Windows, measured with the earlier Python version, needed the screen stream**: a program that
  reads the display at the window's place (Windows.Graphics.Capture) into shared memory on this computer. Nothing
  leaves it, and Windows draws its capture border around that display while it runs. Without it, or for a
  window the driver shows scaled down, each click read the driver's picture (0.2–0.6 s), which mostly
  stopped the area mode as too slow. It gave no "screen unchanged" signal, so a still page was read from the
  driver too. That program was written in C#. It is no longer built or shipped, and the bridge in a Windows checkout has
  none. The Windows app has a new one in Rust, a second mode of `vayun.exe`, for its own
  [repeated clicks](#repeated-clicks-in-the-native-windows-build). It has run under Wine only.
- **Linux: only with RapidOCR**, under X11 only (no Wayland). Run on one Linux desktop with a GPU (an NVIDIA
  GB10 under Xvfb and openbox, not a desktop someone sits at): see "The area mode's checks on Linux" below.
  RapidOCR reads a scaled picture, so small text may be missed where macOS Vision reads it, and it adds its
  time (on the CPU) to each look of the control mode.
- **The control mode does not ask the overlay to step aside**; only the area mode does. A click at a
  point the bar covers would land on the bar, so keep the bar off the control.
- **The driver's pointer overlay** can cover the area while it clicks, and may slow closely spaced clicks;
  `qa/local-model/click_bench.py --pointer both` measures the second.
- **A translucent dimming layer on a dark page** may not change the picture enough to be noticed.
- **About half a second** from the picture it looks at to the click, in which what happens in the area is
  not seen.
- **The overlay stepping aside, and Esc or a moved mouse stopping it, through the real app** are tested
  offline (bridge, core and overlay); `click_bench.py` answers the overlay's part itself, so they are a
  separate desktop check with the app.

### Where it is offered

| Platform | Control mode | Area mode |
| --- | --- | --- |
| macOS | On | On |
| Windows | With two opt-ins, in Rust: see [Repeated clicks in the native Windows build](#repeated-clicks-in-the-native-windows-build). Not run on a real machine yet | The same. The earlier Python version ran it on one machine (Windows Server 2025, NVIDIA A100) |
| Linux (X11) | On with the `local-ocr` extra | Offered with the `local-ocr` extra, the app in front and the input by kind; run on one GPU machine under Xvfb, with the screen stream |

### The screen stream (macOS)

The screen stream is a small native macOS program (ScreenCaptureKit, in `bridge/native/screen-stream`). While
the area mode runs it keeps capturing the agreed window and puts the newest frame in shared memory, where the
local model takes it for each look. The same frames go to the checks made on every picture (the window moved
or changed size, something came over the area), and it publishes the app in front every 10 ms. It writes no
file and records no video. It needs macOS's Screen Recording permission only because macOS puts reading the
screen's pixels under that permission.

Why it is needed: the area mode clicks only on a picture at most 0.6 s old (`watch_area.MAX_AGE`). Without the
screen stream each look asks the driver for a picture, which takes 0.2–0.6 s, so pictures come too late to
click on and the area mode stops with "the pictures were too old to click on, several in a row" (`too_slow`).
None of the checks is relaxed with or without it.

It is macOS only. **The macOS app** (`scripts/build-dmg.sh`, the DMG) has it inside
(`Vayun.app/Contents/Helpers/VayunScreenStream.app`). The first time the area mode needs it, the bridge
copies it to `~/Library/Application Support/Vayun/` and runs that copy: inside the app, macOS counts it as
part of Vayun for Screen Recording, and the app's own signature changes with every update. The copy is
started only when it has the same files and bytes as the helper inside the app, and a new copy's signature and
identifier are checked first, so a program put there that only carries the same identifier is not started. It is
replaced when an update brings a different one, never while it is running; a different copy that is running is
not used. Limits of this check: the helper is started by its path a moment after the check, and a program running
as you could also start its own copy with that identifier, so it does not stand against such a program; the
comparison covers file contents and links, not permissions, extended attributes or empty folders; and
`VAYUN_SCREEN_STREAM` (below) skips it. **A checkout** builds it from source, once:

```sh
scripts/build-screen-stream.sh     # needs the Command Line Tools (xcode-select --install)
```

This writes `build/native/VayunScreenStream.app` (`VAYUN_SCREEN_STREAM` points the bridge at a
build elsewhere). Either way, switch it on in System Settings → Privacy & Security → Screen & System Audio
Recording, where it shows as `VayunScreenStream` (macOS adds it to that list the first time it starts
without the permission). It is signed with a fixed identifier, so the permission survives rebuilds and app
updates.

What macOS keeps with the permission is the requirement the helper was signed with when it was granted. For an
ad-hoc build (no `APPLE_SIGNING_IDENTITY`, today's DMG) that is only the identifier
`com.jirawatp.vayun.capture`: any program you run that is ad-hoc signed with that identifier gets the
same Screen Recording permission (the bridge itself runs only a copy identical to the app's helper). A build signed with a Developer ID also names the signing team, so only that
team's builds match. The ad-hoc gap is accepted for now; signing the app with a Developer ID will close
it. Going from an ad-hoc build to a Developer ID one should keep the permission (the kept
requirement names only the identifier); going back asks again. Neither move has been tried yet.

Without it the bridge's log says "the screen stream helper is not built … run scripts/build-screen-stream.sh",
and the area mode uses the driver for every look as above; the same happens if it cannot start (no
permission). On macOS and Windows the control mode does not use it. On Linux neither mode runs without the stream (below).

### The area mode's checks on Linux

The Linux driver reads a window in at least 0.8 s (it waits for an update on every read), too slow for the
area mode's background check of the window's title and text, which must finish within 1 s. So on Linux, with
the screen stream and RapidOCR, **the checks read the stream instead, and the driver is read beside them**:

- Every second the newest stream frame's text is read (RapidOCR) and the streamed window's title (X11's
  `_NET_WM_NAME`). The frame must be at most 0.6 s old when the check finishes; new words in the area, another
  title, or a check that fails or cannot be made ends the loop; a check later than 1 s drops the stream.
- Every 3 s the driver's own picture is read as well, a second source: its title, size, surroundings and
  words are held to the same agreement. One read that fails ends the loop, and so do 6 s without a finished
  read. No click is sent while it runs: the driver takes one call at a time, so a click sent then waited for
  the read, landed late, and hid a pointer move of yours. The read is also held against the stream: the
  window's title then, a stream frame from while it ran with the same picture block for block, and the same
  words in the area. A stream that keeps vouching for an old picture finds no such frame, and the loop stops.
- A stream frame that records another window over the target ends the loop: the driver's picture there shows
  the window's own pixels under the cover, so the loop never goes on with the driver instead.
- **Vayun's edge ring** is not counted as over the window, so a maximized window, or one against the
  screen's edge, can be streamed with the ring up. The helper lets a window above the target through only when
  the X server itself says that all of these hold: its input shape is empty (SHAPE 1.1: a click there goes
  through); its thinner side is at most 32 px; and every window in it is the app's (X-Resource 1.2: the process
  of the client that made it) or the window manager's (its frame), with at least one the app's. Any of these it
  cannot read, a window of another client, or one that takes clicks (the bar, a question) counts as over the
  window, as before. The app's process is the bridge's parent (`VAYUN_APP_PID` names it for a bridge
  started beside the app), and only if its program is `vayun`; with none, every window counts. A title or
  `_NET_WM_PID`, which any X client can set, is not used. The app gives its strips (and the ink) an empty input
  shape on Linux; tao's click-through left the top-left pixel taking clicks.

**On Linux `watch_and_click` clicks only with the screen stream, in both modes.** The driver's picture there is
the window's own pixels, even where another window covers them, and only the stream tells a window over the area
or the control. In the area mode the stream gives the pictures and the cover check; in the control mode the
pictures still come from the driver, and the stream is asked before every click whether a window is over the
control (its box with the 8 px slack) and whether the window moved, with the same 0.06 s limit as the area mode.
Instead of clicking without that check, `watch_and_click` does not run, and nothing is clicked, when:

- no helper is built or offered. This is checked before you are asked. The answer says why without the helper's
  path: in a checkout "not built: run scripts/build-screen-stream.sh, then restart Vayun", in the installed
  app "missing from this installation: reinstall Vayun", and when it is there now but was not when
  Vayun started, "restart Vayun to use it" (the bridge looks for it once, when it starts);
- the stream cannot be opened or used: no window in the helper's list matches the driver's, the helper does not
  answer or fails to start, the window moved before the helper started, no first frame came (in the area mode, also
  a first frame that does not agree with the driver's picture: in both modes, as the helper finds the window by
  its title and size), or the helper is older than the bridge (other cover
  rules, another shared memory layout). A failed open is tried once more, with the same checks, before it ends:
  a compositor's fade or the question's own window can make the first try fail. The control mode opens the
  stream before it asks you, the area mode after your yes;
- a stream in use stops during the run (the helper ended, its check came too late, or it could not be read).

Each ends with `unsafe` and says why, except a stream that stops in the control mode: there the next click's check
of the window's place fails first when it can (`unsafe`), else its cover read finds no answer (`cover_unknown`).
Either way nothing more is clicked. The reasons name no path of this computer. macOS and Windows are
unchanged (without the stream, the driver every cycle). Without RapidOCR (the `local-ocr` extra), Linux does not
offer `watch_and_click` at all.

In the control mode Vayun's own bar, question and mascot count as over the control (in the area mode the bar
and the mascot step aside; in the control mode they do not): the run then ends with `covered`, and says to move the
bar, turn the mascot off or use the area mode.

The desktop shell's own UI, on Linux. GNOME Shell draws its Activities overview, top-bar menus, the Alt-Tab
switcher, the run dialog and the lock screen inside the compositor, not as windows over the target, so the stream
does not see them. Two more checks, in both modes, just before every click (with the cover read):

- **The pointer grab, on every X11 desktop**: the shell holds the pointer while that UI is open. The bridge asks the
  X server for the pointer and lets it go at once; when another program holds it, the click does not go (`covered`,
  "the desktop's own menu, overview, switcher or lock screen may be open"). An app's own menu, a drag another
  program holds, or your own held button stops it too. For about 0.1 ms per click the bridge holds the pointer: a press in that instant is
  not delivered.
- **The overview, on GNOME** (`XDG_CURRENT_DESKTOP` names GNOME, or is not set): GNOME Shell's `OverviewActive`,
  read over the session D-Bus with a `gdbus` process per click (so `gdbus`, from GLib, must be installed). It
  waits at most 0.3 s, and its time counts in the cover read's age: an answer slower than about 0.05 s makes the
  read too old (0.06 s), the read is asked once more, and if it is slow again the click does not go
  (`cover_unknown`). With no GNOME Shell on the bus, only GNOME Flashback (`XDG_CURRENT_DESKTOP` names
  `GNOME-Flashback`) is taken to have no overview, and only the pointer check runs there. Anywhere else the click
  does not go (`cover_unknown`): the bus asked may not be the desktop's own (one GLib started for this process, a
  stale address, `dbus-run-session` or `ssh -X`). A desktop that names itself and not GNOME (KDE, Xfce...) is not
  asked.

An answer that cannot be had (no X display, an X error, no `gdbus`, no answer from GNOME Shell) ends the run with
`cover_unknown`: the click does not go. On GNOME 46 on Xorg (a VM), the pointer was held in the overview (opened
by key or over D-Bus), the top-bar and calendar menus, Alt-Tab and the run dialog.

Still not seen, on any desktop:

- **UI the shell shows without holding the pointer**: notification banners, volume and brightness pop-ups, an
  extension's own pop-ups. A click can go into them. On a desktop other than GNOME, also a shell overview or menu
  that does not hold the pointer; that was not tried.
- **The time between the last check and the click**: the click leaves after the last check, and the X server
  delivers it to whatever is there then; a window that appears in that time (a few ms, more on a busy machine)
  gets it.

## Memory

Once loaded the model holds about 4.5 GB in 16-bit precision (about 9 GB in float32 on a CPU),
plus about 1.5 GB to work. Before PyTorch loads it, the free memory on the device is checked (on a
CUDA card shared with other programs, what is free now); with too little, `locate` answers "not
available: only N GB free" and tries again at the next call. A load that fails for any other
reason is not tried again until the bridge restarts. The load time is written to the run log
(`load_ms`) with the call that loaded it.

## Known limits

- **The score does not say whether a target is there**: the model points at what looks most like the
  description even when it is absent, so `locate` answers a candidate with the text under it to judge.
- **Small targets in the whole picture**: a 22 px target in a 1944x1215 picture was hit 17 times in 100;
  with a `region` around it, 99 in 100. Give `region` when the target is small.
- **Memory**: about 5 GB from the first load until the bridge exits.
- **The model's thread cannot be stopped**: past its time limit the call answers "Not available: the local
  model did not answer within 60 s", and until the thread ends (also after a stop) later calls answer "Not
  available: the local model is still working on an earlier picture".
- **A driver call cut off by its limit resets the driver**: a picture read, keeping the point or the check that
  runs out of time is cancelled, and the driver's names from before (`osd_locate_N` from earlier answers) are
  gone; using one then fails with a NameError, never clicks elsewhere. After a check that failed, the answer
  gives the point as numbers only.
- **Linux has no text recognition** in the driver: the check under the point says "unchecked" there unless
  the `local-ocr` extra is installed (RapidOCR, see `watch_and_click` above).
- **Windows**: where symbolic links cannot be made and the Hugging Face cache is on another drive, staging the
  files fails ("not available"). Windows text recognition for the check is not yet verified on real hardware,
  nor PyTorch on MPS.
- **Window titles**: a title that contains `onScreen=false` or `Coordinate mapping: stale` makes the picture
  wrongly unusable (cautious: never wrongly usable).
- **`watch_and_click`**: its own limits are in [its section](#known-limits-of-watch_and_click).
