[← Vayun](../README.md) · [All guides](README.md)

# Privacy: what leaves your computer

Windows installers also put `vayun-mcp.exe` next to `vayun.exe`. This smaller
stdio entry point uses the same loopback token and permissions. It has no
separate key store. Installing the package does not edit client configuration.

The optional developer test in `qa/check_windows_decision.py` creates a
temporary Vayun profile and WebView data under `build/`. The local case uses
a fixed sample window. With explicit permission the online cases send the
sample status or sample window image and option descriptions to OpenAI using
the existing decision credential. They can incur API charges. The JSON report
contains counts, timing, decisions and dimensions. It excludes images, keys
and recognized text. The test closes its own processes and requests removal
of the temporary profile on exit.

This page describes what Vayun sends, to whom, and what it keeps on your computer. The
[README](../README.md#what-leaves-your-computer) has the short version.

## Native Windows development package

The [experimental local search](local-model.md#read-only-search-in-the-native-windows-build)
uses two local confirmations for one explicit `/locate` query. They cover processing and
capture of the named foreground window. The driver is opened with global
input disabled. Only the verified local GUI-Actor model receives pixels
and the description. There is no model server, API key, saved note, input
action, persistent frame or task history for this command. The result is a
possible position relative to the approved image. Other clients can see
the status of a local task as usual.

The separate `/locate-click` opt-in enables a mouse-capable driver only
for the named app. The first two questions cover the local model and
a window capture, in which Windows also reads the text on this PC. A
third asks to check a fresh image. The last shows the point and the
text there, and asks for one final local capture followed by one left
click if the window, image and target still match. No image, point or
text goes to a provider. Any interruption or mismatch ends this attempt.
The regular `/locate` command and planner position searches remain read-only.

The [repeated click option](local-model.md#repeated-clicks-in-the-native-windows-build)
requires its own opt-in. The local model and Windows OCR process images
from a single foreground window. Vayun holds the reference appearance
and text in memory to check each match. The final approval covers repeated
reads and pointer input for the displayed scope, time and click limits.
The optional region restricts the target. Matching still reads the window.
With a region, the last question shows a picture of that area with the words read in it. The picture stays in memory
and in that question. After your yes a second process of `vayun.exe` keeps the newest picture of the window's place on
the screen in memory, for this run only. Vayun does not click while another window is over the area. That process writes
no file, has no network and gets no key or setting. It ends with the run.
The direct command runs locally. For a planner proposal the first text
request goes to the selected local model server, including the user's app,
target and limits. The planner receives no pixels or OCR from this run.
Stopping or losing the target ends the run and releases the driver.

With the model's files on this PC, the task model may propose
[such a search in the middle of a task](local-model.md#the-tools-in-the-middle-of-a-task-in-the-native-windows-build),
also for a spoken task, and in Private mode for the app you picked. The search and its picture stay on this PC, each
after its own question. The answer goes to the task model, here or hosted, only after a question that shows its exact
text: the point, the score and the words at that place. After repeated clicks the task model is told how many
were sent and why they ended.

With `VAYUN_NATIVE_LOCATOR=1` an ordinary task on the local visual bar may instead offer the same
search after its first approved text request to the local model service.
That service may log or forward task text. The search question identifies
the proposed app and description from the user's request. The planner is
discarded before asking for local processing and image capture. The task
and result follow the user's normal history preference. No screenshot
or coordinates are sent back to the planner by this search. A later
follow-up can share a previous summary under a new approval.

For a longer local task the first model response may instead propose
`locate_for_plan`. A third prompt after capture names the selected
on-device planner and the estimated point. Approving it sends the request,
app, description and window-relative pixel coordinates to the local model
server once. That server can retain or forward them. The search image,
OCR and point are excluded from later model requests. Any subsequent
image requires a new approval and capture. The estimate cannot be used
as a desktop observation or a click authorization.

This path opens the 11 pinned model files from an existing local folder,
checks sizes and SHA-256 on the handles it will use and reads tensors from
the checkpoint. No model files, verification cache or screenshots are
written. The explicit CLI check `VAYUN_VERIFY_LOCATOR=metadata` inspects
file sizes only. `sha256` also reads the contents. Neither runs inference.
Settings and ordinary Doctor runs skip that file inspection.

The isolated Windows build writes its dependency notices and a SHA-256
receipt to the local build work folder. It uses the checked-in licence
texts, offline dependency metadata and file hashes from the build.
These checks need no network, credentials or personal app content.
The optional `-BuildInputs` rebuilds generated files in `dist/` and
`build/` (launcher, speech, vision and the native Cargo target). It uses existing local toolchains and caches.
The separate clean-machine installer preparation writes a Tauri
configuration and verified desktop copy to
`build/<Name>-work/installer-target`. The optional bundle step uses
the local CLI and its NSIS tools. It writes installer artifacts under
that target. This build script does not run the installer.

The `native-runtime` development package uses the same desktop driver inside
`vayun.exe`, provider catalogue, and existing local model origins. What its read-only launcher
policy shares, and with which server on this PC, is under
[Reads under a task policy](#reads-under-a-task-policy). A text-only local Act request can share recent actions, including
typed text, and short window captions with the selected local server. Visual
Act requires a separate opt-in and approval for each image.

In that isolated build, a direct local request such as “Read this window”
can use two approvals. The first allows Vayun to identify the foreground
window on this PC, including its process, title, focus and bounds. The
next shows the process name and local model. Only after approval can
Vayun capture one image of the same window and send it with the request
and selected reply language to Ollama or LM Studio. The image itself
may show sensitive text or the window title. The server may retain or
forward this data. No separate caption, saved notes, earlier request,
window list or identifier goes to the model. The reply cannot trigger
another capture or an input. A pause discards the selection.

In the native development build, selecting Qwen Omni as the task model
permits a new typed Act, Guide or Dry run request to use Alibaba Cloud
after the local approval. WinHTTP connects over TLS directly to
`wss://<workspace>.<region>.maas.aliyuncs.com/api-ws/v1/realtime`
for the configured Beijing or Singapore workspace. Vayun resolves
`DASHSCOPE_API_KEY` for this destination. What each mode sends is the
same as for a [hosted task model](#hosted-task-models-in-the-native-windows-build).
Each request uses a separate connection. The [window pictures](#window-pictures-for-hosted-models)
of the reads you approve go there too. OCR text and voice are excluded. A fresh task
does not include earlier requests. A task that another agent hands over through MCP can use this model as well,
after the same approval. It sends no saved notes and no language of yours, and never goes on from another task.

With **Streaming** as the task model and no voice on, a typed request in Act, Guide or Dry
run goes the same way to Google's Gemini Live, after the same approval. WinHTTP
connects over TLS to the Gemini Live address below. `GEMINI_API_KEY`
goes in the `x-goog-api-key` header only. Google gets the same text and
[window pictures](#window-pictures-for-hosted-models) as a hosted task model would, and
one function through which it returns the answer. Vayun drops what the model says aloud without playing
or keeping it. Only `gemini-4-live` is used, because its price is known. If
`VAYUN_LIVE_MODEL` names another model, the task stops before the key is read. Both
realtime task models count toward one limit for as long as Vayun runs, `VAYUN_BRAIN_CAP_USD` or US$3.
Private mode uses neither. The saved chat model then runs the task, and the question names it.
A background window and MCP tasks work as with Qwen Omni.
Every desktop read and input still needs separate approval.

On Windows x64 the native OpenAI voice worker connects to
`wss://api.openai.com/v1/realtime` using the OpenAI key from the app's
usual environment or key store. The Decision Model key is separate.
The Qwen voice option uses the same regional DashScope workspace
address and key described above, independently of the selected task
planner. A workspace or region change cannot redirect an active worker
when it reconnects. Switching the selected voice clears the saved switch.
Gemini Live connects directly to
`wss://generativelanguage.googleapis.com/ws/google.ai.generativelanguage.v1beta.GenerativeService.BidiGenerateContent`.
The `GEMINI_API_KEY` credential goes in the upgrade's `x-goog-api-key`
header. The native voice worker checks the price table before connecting
and accepts only the configured default `gemini-4-live` for this provider.
Google receives the conversation instructions, audio for detected speech
and replies from the conversation tools. The service can return
transcriptions of both speakers. These are processed in memory. Your own
words are shown in the panel and used for the task you ask for. They are
excluded from the app's logs.

OpenRouter voice sends each committed sentence twice. It streams to
`wss://openrouter.ai/api/alpha/realtime` and posts the sentence as
16 kHz mono WAV in JSON to `https://openrouter.ai/api/v1/audio/transcriptions`.
Both requests specify OpenAI as the only provider. Both use the same
`OPENROUTER_API_KEY` in their authorization headers and can incur
charges. A language hint goes only with the transcription request.
The worker sends one transcription request at a time, ignores late
replies and counts an estimate when it cannot confirm the cost of an
in-flight request. It does not write audio files or retain a transcript
in the activity log.

Choosing Gemini, GPT Realtime, OpenRouter or Qwen and turning on the bar's voice switch authorizes
paid audio. A saved on switch can reopen the session when you open the
bar. Turn it off to stop. Voice stays on while a task runs. You can pause,
resume, stop and change the task and start a new one by speaking. A spoken
request opens the same questions as a typed one. Private mode and Demo
have no Cloud voice, and only the bar on this computer can turn it on.
With "Approve confirmations by voice" on, a spoken yes or no answers the
open question. A question with a picture or a longer text must have been
shown in the panel first.

The microphone opens once both local speech models are loaded, while Vayun
still connects. What you say before the service accepted the session stays
in memory and goes to it after that. If the connection is lost, Vayun opens
it again when you speak, and tries for as long as voice is on, at most 30
seconds apart. The new connection is told the state of the task and up to
eight of your earlier sentences, at most 16 KiB of text, except with Qwen.
They are kept in memory until a task begins or ends, or voice goes off. The
selected provider receives conversation instructions, speech
including a short audio lead-in and voice tool replies. GPT Realtime and Gemini receive a language hint at setup, for Gemini a code such as `th-TH`. OpenRouter can receive it with the transcription. Background voices can trigger the detector. Playback goes
to the local speaker unless muted. Muting playback leaves the microphone
on. On request Windows downloads both pinned local speech models, about
135 MB, from the existing source: the detector, and the recognizer that
hears "stop" and "pause" on this computer without the cloud. Voice does not
turn on without them.

The provider you talk to also gets what [Cloud voice](#cloud-voice) lists for a
task: whether one runs, is paused or asks something, and with Gemini, while the
speaker button is on, the text of a result or a question to read aloud (up to
600 characters each). The rest goes only with its own switch on, both in the
panel and in the saved settings. None of it adds a destination, file or
permission. Vayun makes the two pictures itself:

- **Show the task's window**: one JPEG, at most 640x360 and 192 KiB, of the
  picture that the task's own model was given last. No new capture is made. With
  this box ticked the titles of the task's steps go too, and with "Approve
  confirmations by voice" on also the words of the open question.
- **Show my screen when no task runs**: one JPEG, at most 960x540 and 192 KiB,
  of the main display. Vayun copies the display once, as you start to speak,
  and only when Windows says for certain that your desktop is unlocked and the
  display is on.

Neither goes in Private mode, and nothing goes from a task that is bound to one
app but whether it runs, is paused or asks something. No picture is written to
disk or logged.

The hourly cost estimate uses the existing `live-voice-spend.jsonl`
beside the app's MCP file. It contains times and amounts. Turning voice
off and on does not reset that estimate. The app stops at an estimated
US$5 per hour, with a conservative allowance for missing reports.
Actual billed charges may exceed that estimate.
The transports reject redirects and do not use Windows login credentials.
The transport writes no recordings or task files. Reported usage can
lag a bill, especially if the connection drops during a reply.

For a fresh Private visual task the local server can receive the exact
app name from Settings, the goal, your saved notes for that app, up to 12 recent
actions including typed text and one approved image of that foreground app per
request. A different app and its notes, prior tasks, streaming and batches are
excluded. The task and each read or input need separate approval.
A change to the sharing scope ends the task. The optional Classic
bar also excludes saved notes and prior tasks. It uses the same local
model endpoints and approval requirements as the ordinary bar.

In the native Windows build, once you approve the model for an Act or Guide
task, Vayun compares the names of the running apps with the request on this PC.
If the request names exactly one, Vayun asks to read that app before the first
model request, with the usual question. The model, the MCP client, the logs and the
disk get no list of apps. It does not look at titles, and a Private task makes no list. A Dry run does the same before its
one look.
If an app that the task has read quits or restarts before a later read, the
model gets a fixed sentence that says so and may ask for a new read.

### Hosted task models in the native Windows build

With OpenAI, OpenRouter, DeepSeek, Google, Anthropic or a server of your own
as the task model, a request you type in the bar and an approved MCP task can
use it in Act, Guide and Dry run. Vayun first asks on this PC. The question
names the provider and model, how the request travels, and what may be sent:

| Mode | What the approval allows | On the desktop |
| --- | --- | --- |
| Act | Up to 40 requests. Each can hold the task, the last 12 actions with typed text and coordinates, and short app captions, at most 16 KiB of history, and one picture of the window you approved last with [its controls](#controls-that-go-with-a-picture), or [its text](#text-of-a-window-for-models-without-pictures). | Each read and each input has its own approval. |
| Guide | Up to 40 requests. Each can hold the task, the last 12 steps it showed, short app captions, and one picture of the window you approved with its controls, or its text, the latest one only. | One approval covers up to 16 reads of one app window within five minutes, one after each step you do. The question says so. No input. |
| Dry run | Up to 3 requests with the task. After one read that you approve they also hold a picture of that window with a short caption, [its text](#text-of-a-window-for-models-without-pictures), or the caption alone. The question says which. | One read at most, with its own approval. Without it the plan is made from the request alone. No input. |

No mode sends the whole screen by itself. In Act the build without Python can
ask for [one whole screen](#one-whole-screen-on-windows). The instructions and the chosen reply
language go with each request. `VAYUN_MAX_TOKENS` limits a reply, and on
OpenRouter `VAYUN_REASONING` and `VAYUN_HOSTS` are sent as the effort and the
hosts to try first. Vayun drops the model's thinking without showing or
keeping it. It does not repeat a request by itself, because the first one may
have been billed. The one exception is a server that refuses the picture, see
below. When a request fails, Vayun shows one of its own sentences,
never the provider's text. The time a question waits for you does not count
toward the task's 15 minutes.

With **Dictation** as the voice, words you dictate into the bar and submit are
the text of such a request, after the same question. This worker gets no audio.

The key is read after you approve and goes only in a header to the provider's
fixed address below. An answer that contains the key anywhere is dropped, and a
task that contains it is not sent. A key shorter than eight characters, such as
the word a server on this PC may want, is not looked for. The
Decision Model key is never used for a task.

#### Window pictures for hosted models

As in the Python worker, a hosted model sees the window it works in. This is on for Act,
Guide and Dry run with every hosted model, a server of your own, Qwen Omni and Streaming, from the bar and for an
approved MCP task. The first question names the provider and model and says that
a picture of each window you approve goes there. Then each read asks again, with the name
of the app and of the provider. Nothing is captured before that second yes.

- **What goes.** One picture of the one named window in front, at most 1280 pixels a side, with the
  next request only. It shows whatever is in that window, also private text. In the build without Python the window's
  [controls](#controls-that-go-with-a-picture) go with it. No picture stays in
  the history of the task, in an event or in a file, and the MCP client never gets it.
- **Background windows.** In Background mode, or with **Send input directly to controls** on, the picture is of
  one background window. It can show what other windows cover on your screen. Both questions say so. When the
  worker can type, the picture also shows what it typed, and the window's title does not go along.
  In Background mode the model may ask to [take over](rust-migration.md#a-step-that-takes-over) the mouse and
  keyboard. After your yes the same window is read in front, with a question each time, and goes to the same model.
  The steps there, with typed text, are then among the recent actions it gets. To give you your window back Vayun
  keeps its handle, title and program name in memory until the task ends or pauses. They go nowhere.
- **Private mode.** The provider gets the task, the exact name of the app you picked and pictures or captions of
  that app, nothing else. The first question names the provider, the model and the app. A read or step for
  another app is refused before anything is captured, and so is a whole plan that has one. A Dry run may
  look at that app once, after a question of its own. A request can go on from the task just finished in the bar, with the previous request
  and its summary, after a new question that names the app again. The task is in no saved history, and no later
  request outside of Private mode gets it.
- **How large.** A picture of up to 768 KiB goes unchanged as PNG. A larger one goes as a JPEG with as
  many pixels. Anthropic's models get a smaller JPEG of a tall window, such as 1092x1092 pixels of 1280x1280. A request
  has at most 1 MiB. Qwen Omni and Gemini Live get at most 200,000
  characters of picture data, and `VAYUN_BRAIN_PICTURE_MAX` can set a smaller longest side for them.
- **If the server refuses it.** After "request too large" (HTTP 413) Vayun sends the same request once more with a
  smaller JPEG of the same window. If the model takes no pictures, Vayun sends it
  once more without the picture, and the rest of that task gets captions only. Later tasks of that model get
  [text of the window](#text-of-a-window-for-models-without-pictures) until Vayun restarts, and the
  questions say so. A background task ends there instead, and the next one works from that text.
  Vayun keeps the provider, model and address of such a model in memory only.
  There is one such repeat for a request at most, and it counts toward the 40.
- **Checked plans.** The model can propose a [checked plan](rust-migration.md#checked-plans-on-the-windows-bar)
  for the window it saw. The text and pixels that Vayun reads to check it stay on this PC.
- **Answers of the local tools.** With the [opt-in](local-model.md#the-tools-in-the-middle-of-a-task-in-the-native-windows-build)
  a model of the bar can propose the local search and repeated clicks. The search and its picture stay on this PC. What
  the search found goes to the provider only after a question that shows the exact text: a point in the window,
  a score and the words at that point. That nothing was found, how many clicks a run sent, how long
  it took and why it ended go there without another question. They hold no words from the window, and the questions before
  say so. The provider's own words for the target are repeated in the answer.
- **When none goes.** Task policies and MCP Drive never use
  this. A Dry run sends one picture at most. Pause, Stop, your own input, and a changed model, key or Private setting drop a picture
  that was not sent yet, and stop one that is on its way.

`VAYUN_HOSTED_PICTURES=0` in the shell that starts Vayun turns the pictures off. The model then gets short
captions, and the question says "No screenshots or OCR". Background work with a hosted model then does not start.
The variable cannot turn anything on.
This adds no destination, permission, key or file.

#### Controls that go with a picture

As in the Python worker, a task model that sees a window also gets what its app reports to Windows (UI Automation): a
local model that accepts images, and every hosted one. Both belong to one read, with one question.

- **What goes.** The app's name, the size of the window, and for each control in view its number, kind, name, state,
  place and the text in fields and lists. That can be a document, a message or a file name, also where the picture cuts
  it off. At most 6,000 characters go with one picture. The model can then name a control by its number.
- **What does not.** The value of a password field and its length are never read. Your saved keys and known key formats
  are taken out first. That is so for this text only: the picture shows what the window shows.
- **Where it goes.** To the same model as the picture, with the same request. If the server refuses the picture, the
  request that follows has neither. The MCP client that started a task does not get it.
- **What you are asked.** The first question and that of each read say that names, values and places are shared.
- **What stays.** The list is dropped after one request. The last 12 actions keep the name and place of the control
  that each input was for. Neither goes into a file or a log.
- **When none goes.** If the app reports no controls, the picture goes alone. With **Visible pixels only** no app is
  asked for its controls. A checked look after a plan and the local tools read none.

`VAYUN_WINDOW_CONTROLS=0` in the shell that starts Vayun turns this off too. This adds no destination, permission,
key or file.

#### One whole screen on Windows

In the Windows build without Python, a step that names no app can read one whole screen, as the Python worker could.
The agent of an MCP client can ask for it, and a task model that sees pictures in Act.

- **What goes.** One picture of one screen, at most 1280 pixels a side: every window there, the taskbar with
  its icons and clock, the desktop and any message that appears at that moment, also private ones. The size of the
  screen and the name of the program in front go with it. No controls and no text are read for it.
- **What does not.** Other screens. Vayun's own windows, and what a program keeps out of captures: Windows leaves both
  out of the picture.
- **Where it goes.** To the MCP client that asked, or with the next request to the task model that the question names.
  A voice conversation that may see the task never gets it. It goes into no file, log, event or history.
- **What you are asked.** Each such read has its own question. It says that everything visible on that screen is
  shared, and with whom. No other approval covers it, and the look at the result of a click asks again. It is always
  asked in Vayun, never in the form of an MCP client, because it names a program that the client may not know of.
- **What a click asks.** The question names the program whose window is at that point. Windows says which one it is.
  If another window is there, or the picture around the point changed, there is no click.
- **When it is refused.** In Private mode, for a task that is bound to one app, in Background mode, in Guide and Dry run
  of the task model, and with a task policy.

This adds no destination, permission, key or file.

#### Reads under a task policy

With `VAYUN_TASK_POLICY` set, the build without Python runs [one read-only task](task-policy.md#on-windows-x64) and its
follow-ups in the one app of Private mode.

- **What goes.** Your request and its changes, the app's name, saved notes for this app, and each read you allowed: one
  picture of the front window, or the names, values and places of its controls. The last picture, the last text and up
  to 12 earlier requests with their answers go along with later requests of the same task.
- **What does not.** No other app, no input, no value of a password field, and no text recognized in a picture. Your
  saved keys and known key formats are taken out of the text of controls.
- **Where it goes.** To the model at the address in the policy, on this PC, without a key. Redirects are not followed and
  no proxy is used. That server may keep or forward what it gets.
- **What you are asked.** One question before each request of yours, naming the model, the address and what goes along.
  One for each read, in Guide and Dry run too.
- **What stays.** The conversation is in the memory of the app until its worker ends. Nothing is in History, a log or a
  file.

This adds no permission, key or file. A server under **Custom** on this PC is a possible destination, as for other tasks.

#### Text of a window for models without pictures

In the build without Python a task model that takes no pictures gets a window as text. That can be a local model whose
name is not known to accept images, any local model in Guide or Dry run, or a hosted model that refused a picture. It
applies to the bar and to an approved MCP task, in front, in one background window and in Private mode.

- **What goes.** The app's name, the size of the window, and for each control in view its kind, name, state, place and
  the text in fields and lists. That can be a document, a message or a file name. If the app reports no controls, or none
  of its page yet, the text that Windows recognizes in the window goes instead, and the list says so. At most 12,000
  characters go with one request. No picture goes along.
- **What does not.** The value of a password field and its length are never read. Your saved keys and known key formats
  are taken out first. Nothing is read from Vayun's own windows or from a window you did not approve. A dialog or menu
  that the app opened from the approved window can be a part of what it reports.
- **Where it goes.** To the model that the question names: Ollama or LM Studio on this PC, which can keep or forward
  it, or the provider of a hosted model, which can keep it. The MCP client that started a task gets step titles and the answer,
  not the list.
- **What you are asked.** The first question says that names, values and places are shared. Each read asks again and
  names the app and the model. A background window can be covered by others, and the questions say that too.
- **What stays.** The list is dropped after one request. The last 12 actions keep the name and place of the control
  that each input was for. Neither goes into a file or a log. A question about an input shows the name of its control.

`VAYUN_WINDOW_CONTROLS=0` in the shell that starts Vayun turns this off. The model then gets short captions, and it
cannot work in background windows. This adds no destination, permission, key or file.

**A server of your own** gets the requests at the exact address from
**Settings → Models**, or from `VAYUN_API_BASE` in your shell. The question
shows its name and port. `VAYUN_API_KEY` is optional and goes to that address
only. If the address is plain http on another computer, the key, every request
and every picture cross the network unencrypted, and others on it can read and
change them. The first question of every task and Settings say so, and
`--doctor` adds a line. Someone who changes an answer can steer the task, but
cannot answer a question for you. No other provider and no Decision Model can
be used over plain http on another computer. Redirects are off. A new address, model or key ends a running task and its approval.

#### A proxy between this PC and a hosted service

If your network uses a proxy, the native Windows build sends its hosted connections through it, as the Python version
did. That covers task models, realtime voices and models, the transcription of OpenRouter, the Decision Model,
`--doctor --ping` and the speech download from GitHub.

- **Which proxy.** `HTTPS_PROXY`, else `ALL_PROXY`, in the environment Vayun was started with. If that names no proxy, the
  address you set by hand under **Settings → Network & internet → Proxy** in Windows. Vayun does not run a setup script
  (PAC). `NO_PROXY` and the exceptions in Windows name what goes direct.
- **What it gets.** The name of the service, such as `api.openai.com`, the time and the size of the traffic, and the
  proxy's own name and password if its address has them. The connection to the service stays encrypted from this PC to
  the service, so the proxy cannot read your key, your words, sound or pictures.
- **What never goes there.** Anything for this PC, such as Ollama, and a server that you reach over plain `http://`: a
  proxy could read all of it.
- **If it cannot be used,** Vayun connects to nothing hosted and says why. It does not go around the proxy. SOCKS is not
  supported. Realtime voices and models need a proxy address that starts with `http://`.
- **Its password** is used for the proxy only. It is in no log, error or report. Vayun does not store it.

Before the first realtime connection through a proxy, Vayun checks once on this PC, with a made-up key, that Windows
does not show the proxy the key. If it would, that connection is not made.

An approved MCP task takes the model from your settings. The MCP client names
no provider, model, address or key. Your saved app notes, the app in front and
earlier turns never go with it. The client that asked gets step titles and the
answer or summary. `VAYUN_NATIVE_CLOUD_HANDOFF=0` turns these MCP tasks off,
and Vayun then gives that as the reason. In Private mode the provider also gets the name of the app you picked.

After a task in the personal bar, also one that you stopped or that failed, a separate
approval can send its request and summary with a new
request to the hosted provider and model you saved, including Qwen Omni.
These fields can contain text from the earlier task. Up to seven requests before it and
the titles of the steps that ran [can go along](#bar-conversation), and the question says so.
Earlier images, notes, window text and permissions for input do not. The new turn has the
limits of its mode. If you changed the model since, the question names the one that had the conversation.

The [directed background option](rust-migration.md#directed-background-input-on-windows)
can capture a covered window. A silent MCP client can receive approved images
or OCR. A Background task from the bar can send an approved image to Ollama or LM
Studio, whose server may retain or forward it, or to the
[hosted model](#window-pictures-for-hosted-models) you saved. MCP Drive and the bar have distinct
permissions. MCP accepts left, right and double left clicks, anchored
scrolls and drags within the named window. The planner accepts the
same gestures. Both follow the saved Background input preference. Each
gesture requires a new prompt. A follow-up from the bar can send the previous
request and summary to the same model. Its question says so. A task from the
bar can also send the [saved notes](#windows-setup-and-local-previews) for its app, counted in the
question. Earlier pictures stay out. The driver may
send a local pointer position and display a temporary takeover panel
during a drag. Rust checks the enabled client area, process, window
class and geometry of each recipient in memory using Win32. Two local
verification images of the same window are used for the gesture. Only a status
is returned from those checks. A subsequent image requires new approval.
The process keeps window identifiers and geometry for comparison, never
writes these images to disk, and requests no global input or focus change.

The bar and Handoff allow up to three different edits per task, each with its own approval and new images.
It keeps temporary fingerprints of proposed edits in task memory to
prevent repeats. Images may reveal what was typed.

The separate [background Handoff](rust-migration.md#background-handoff-on-windows)
experiment lets a keyless Ollama or LM Studio model, or the hosted model you saved, plan a new MCP task.
That service can receive the goal, recent actions and the latest
approved image, including text in a covered window. It may retain or
forward them. The editor removes the input value, key and raw
receipt from the recent action history. Images and the summary can still
reveal them. The requesting MCP client receives the resulting summary.
Model, image and input questions stay in Vayun. The client gets no image,
local question, saved notes or form answer through this route. No new
file or network destination is required. In Private mode only a window of the picked app is read or used,
and the model gets the name of that app.

The background editor for silent MCP Drive checks
whether a standard text field already has focus during an approved
image read. Its local checks include the focused control and parent
windows, process and thread identifiers, the foreground focus, cursor,
title, geometry, password masking and the clipboard sequence number.
It does not retrieve control text or clipboard contents. Approved
images, OCR and [lists of controls](#optional-rust-agent-on-windows) may still reveal whatever is in that window.
Proposed edits are shown for local approval. Dispatch uses addressed
Windows messages. The client receives dispatch status and whether
the local verification image changed. It needs separate permission
to read the window again. These checks add no file or network destination.

The [local Background editor](rust-migration.md#local-background-editor-on-windows)
is separate from the MCP editor. A hosted model has the same limits here. It requires a new local task and local
approval for model access, for each image and for each edit.
The model can see the request and images, including text that appears
after an edit. The server may retain or forward them. The recent action
history sent to that server omits the proposed input value, key and
raw delivery receipt. Vayun checks the focused control locally. The
read, prompt and dispatch must share the same worker profile and
window binding. No additional file or network destination is used.

The isolated Windows package picks what a local model gets from your saved
settings, [without a launcher variable](rust-migration.md#choosing-a-worker-in-the-isolated-build).
For Act, a model whose name is known to accept images can get an approved
window picture with each request, and the [controls](#controls-that-go-with-a-picture) of that window with it. The first question names the model and the
pictures, and each picture has a question of its own. Any other local model, and every one in Guide and Dry run, gets
[the window as text](#text-of-a-window-for-models-without-pictures). Start the desktop with
`VAYUN_LOCAL_VISUAL_AGENT=0` to share captions only. For MCP Handoff the
variable is `VAYUN_NATIVE_HANDOFF_VISUAL`. Vayun goes by the name and does not
ask the server what the model can do.

In Private mode the local service gets the task and
the name of the picked app. Act adds approved pictures with their
[controls](#controls-that-go-with-a-picture) or the
[text](#text-of-a-window-for-models-without-pictures) of windows of that app and recent actions with typed text. Guide
adds such texts and the steps it showed. A dry run adds such a text once at most. A follow-up can include the previous request
and summary after a new question that names the app. An MCP `run_task` in Act
or Guide sends the task, the app name, the approved text of windows of that app and, for
Act, recent actions with typed text. It sends no picture of a window in front. Its questions appear
only in Vayun, and the MCP client receives step titles and the answer or
summary. From the bar your saved notes for that app go along, counted in the first question. An MCP task gets none.
Other apps and their notes stay out. In a background window the local service gets approved
pictures of the picked app, also for MCP. A hosted model gets what
[the section on hosted pictures](#window-pictures-for-hosted-models) says. Cloud voice and the realtime task
models remain unavailable in Private mode. These routes add no destination, file or
permission.

In the isolated Windows package a Private request can propose an image
read before the first model call using only the saved app name and
request. The user must approve both model access and the read. Local
Guide sends an approved [text of a window](#text-of-a-window-for-models-without-pictures) to the selected local
model before each step it names. This route sends no pixels
to the model and cannot type or click for the user.

<a id="looks-of-a-guide"></a>
In a guide of the native Windows build, with any model, one yes covers up to 16 looks at one app within five minutes:
the first one, and one after each step you do. The question says the number, the time, the app, what each look sends and
to whom. Every look is the usual approved read, so a hosted model that takes pictures gets a new picture of that window
each time. Vayun takes a look only while the app is in front. Another app, a pause or a change of the request needs a
new yes. The model's own words for a step are shown on this PC, and an MCP client that asked for the guide gets them as
the title of the step. It never gets the place.

The circle comes from that same look: the point or the numbered control that the model named. Without a picture or a
list, in the builds where the model gets captions only, Vayun takes one more picture of the window for it and reads its
text with Windows on this PC, and the question says that too. While a step is on screen Vayun watches where the pointer
is and whether a mouse button was pressed, to see when you click in the circle. It does not read which keys you press.
These pictures, their text and the places stay in memory, are dropped after each look and are not sent to
the model, to another program or to a file. No input is sent.

A foreground visual plan can compare a small region of two separately
approved OCR frames in memory. Only the RGB pixels within 12 pixels of
the verified point on each axis are retained between checks. The region
and its OCR text stay local. This adds no capture or network destination.

Local pause words are off by default. In this development build,
`VAYUN_LOCAL_PAUSE=1` offers a tray control for a local foreground task that
runs or waits for your answer, while Cloud voice is off. Opening the microphone
requires a physical F8 in a visible native dialog within 20 seconds. Audio is
processed locally by the packaged recognizer. At most three seconds of sound
wait in memory. "Pause", "stop" or "wait" pauses the task. So does a microphone
or recognizer that fails, and sound that was lost: a "stop" may have been in it.
It cannot grant permission, start another task, or resume one.
Use the tray item again to turn listening off. A pause, the end of the task or
a change of scope ends listening, and the next task needs a new F8. No audio or
transcript is sent to a provider or saved by this path. It uses the existing
speech model cache.

The offline build writes a separate staging directory in `build/`, its SHA-256
receipt and a temporary release snapshot in the matching work directory. The
benchmark and demo-profile doctor write file sizes, resource counts, timings,
hashes and check statuses. The normal installer and active profile are unchanged.

## Optional Rust Agent on Windows

Foreground MCP Drive uses Rust by default on Windows builds with the
`native-drive` feature. The desktop process can opt out with
`VAYUN_NATIVE_DRIVE=0`. In the build without Python this turns Drive off, because
there is no other worker. Windows one-app Drive has additional restrictions
[in Private mode](#private-drive-on-windows). The Drive worker receives no model key.
What Drive does in a background window there is [described above](#hosted-task-models-in-the-native-windows-build).
In the compatibility build background input and voice keep their existing routes, and a separate
[experimental option](rust-migration.md#windows-background-reads) allows
a single window read while another app may cover it. Each prompt names
the app and the image, controls or locally recognized text to be shared with the MCP
client. No stream or input is allowed in this worker. Turning Windows
background input on or off ends the current Drive and revokes pending
replies. The temporary window title stays on the machine.
The optional `VAYUN_FOREGROUND_PID` constraint further restricts this worker
to one process. It cannot grant permission.

### App names, opening apps and the clipboard

These steps exist in the Rust Agent on Windows. Each has its own question that
says who receives what.

- **Running apps.** After you agree, the MCP client or the model you chose gets the
  names of all running apps. No window titles, paths or process numbers are in the
  list. A name can still tell something about you. Known key formats are removed.
  Private mode refuses the request.
- **Bringing a window forward or opening an app.** Vayun compares the name with the
  titles, program names and Start menu entries on this PC. These stay here. If
  several apps match, their program names go to the same reader. If an installed app
  only has a similar name, up to 8 Start menu names do. The question says this first.
  In Private mode no other name is returned. The Windows desktop opens the app
  without arguments. The app then does whatever it does when you open it yourself,
  which can include going online.
- **Typing.** Before each part of a text goes into a field, Vayun asks Windows and its
  accessibility service whether that field hides what is typed. If it does, that part
  and the rest are not typed. Only that yes or no is read. Where Windows cannot tell,
  typing goes on and a paste is refused. With [Visible pixels only](#visible-pixels-only-on-windows)
  the accessibility service is not asked, and the question says that you should look yourself.
- **Pasting.** A local or cloud planner can propose to paste its text. Vayun copies the
  current clipboard into memory and puts the text there. It returns the earlier
  content once the app answers Windows again, usually after about a second and at
  most after ten. The text is marked so that Windows clipboard history, cloud
  clipboard and monitors that respect the marks skip it. Another program can still
  read it in that time. If the clipboard holds something that could not be
  returned, it stays there and the paste is refused. Nothing is written to disk and
  the earlier content is not sent anywhere. If Vayun is ended by force during the
  paste, the earlier content is lost.

#### Visible pixels only on Windows

With **Settings → Privacy and safety → Visible pixels only (Windows)** on, Vayun asks no app for its controls or
their text: not through UI Automation, not through older accessibility interfaces and not with window messages. What
the reader of an observation gets is the picture of the approved window, the text that Windows recognizes in that
picture on this PC, or both, or the picture of [one whole screen](#one-whole-screen-on-windows). The question names just that. The setting sends nothing new anywhere and saves nothing
but itself in `settings.json`. It does not cover the names of running apps, window titles and Start menu entries, which
Vayun compares on this PC to find a window. Nor does it change where an approved picture goes: with a hosted model it
still [leaves this PC](#window-pictures-for-hosted-models). A picture can show more than a list of controls would, such
as photos and the text around a field.

#### Text and controls in an observation

A named observation may include the approved window image and text of the window. In the
build without Python the text is a list of the controls that the app reports to Windows (UI Automation):

- **What is in it.** For each control in view its kind, name, state, and the text in fields and lists. That can be a
  document, a message or a file name, also where the picture cuts it off. The question names this kind of data.
- **What is not.** The value of a password field is never read, nor its length, and nothing below such a field. If the
  app does not say whether a field hides its text, only its name is listed. Known key formats are taken out of names
  and values before the client gets them.
- **Where it goes.** To the MCP client that asked, after your approval of that read. Not into a log, an event or a
  file. It is read once for each approved read and only from that window, with dialogs and menus that the app reports as
  a part of it, never from Vayun's own windows. In
  Private mode only the picked app is read.
- **Decision model.** From a window in front the existing rules below apply. Of a covered window it gets nothing.

An app that reports no controls, or none of its page yet, is read with the
installed Windows OCR engine, and the answer says so. The compatibility
build always reads this way. A plan's full text read then
returns the lines and a digest to the requesting MCP process. An image read
for Vision returns only the caption and PNG. OCR does not
download language packs or contact a service. The worker
keeps only the current target metadata, controls and recognized lines in memory for
validation and same-image reuse. Ending or pausing the task discards them.
Only exact, allowlisted status words can be considered for optional external
status advice. A separate Vision opt-in can send the approved window image
to the chosen provider under the existing rules below. The requesting
MCP client has its own policy for what it shares with its model.

A pointer move uses one Win32 mouse event. Clicks, drags, scrolling and
text still use the bundled driver. Input requires an approved, unchanged
window. With pause-on-input enabled the active worker checks the last input
timestamp and pointer position without recording keys. Windows reports an
aggregate timestamp. Simultaneous human and automated keystrokes during
dispatch cannot always be distinguished. No additional endpoint, permission
or persistent user file is introduced by this worker.

A pause, a touch or a change can cut a model request of this worker. Vayun
cannot tell whether the service had received it, so the request counts
towards the limit of 40 and its late answer is dropped. Resume never sends
it again by itself: Vayun asks for a new look at the window, or, when no
window was read yet, asks again to send the same data and says how many
requests are left. If a step could have sent input when it was cut, the model
is told not to repeat it. If a step was refused before any input, the model
gets the reason in fixed words and may propose a new read, at most three
times in a row. The same goes for an answer of the model that proposes nothing:
its next request says so in fixed words, and nothing of that answer is kept.

A change you type or say while a bar task runs is shown in full in a new
question that names the model. It reaches the model only after you allow it,
together with the task and the recent steps named there. This now also
covers a cloud model, and tasks in one background window or in the selected
Private app. An MCP client cannot change a running task this way.

You can change a task that an MCP client handed over in the same way. Your
words go to the model that already works on it, after the same question. That
question never appears in the client. From then on the client gets no step
titles, questions or answer, only where the task stands. Your app notes do not
go along.

The manual [Windows check](../qa/foreground/README.md) uses an isolated
temporary profile under `build/`. Its test window records its own geometry,
initial cursor position, focus and event counters there. It compares
characters in memory and never writes typed text or screenshots. The
client writes timings and image dimensions to `build/real-foreground.json`.
It connects to a local MCP process only. Closing the test deletes the
temporary profile on a normal exit. A crash can leave the directory behind.

The Windows MCP Demo Handoff runs scripted tasks in memory without a
model, real capture or input. In the compatibility build the desktop flag
`VAYUN_NATIVE_HANDOFF=1` also allows the local planner described below for
eligible Act tasks, and cloud tasks use the existing worker by default. The build
without Python needs no flag for either. Model sharing, reads and inputs each require consent.
This introduces no additional network destination or stored preference.

On Windows, an eligible [MCP Dry Handoff](rust-migration.md#windows-mcp-handoff)
asks before sending the client's goal to Ollama or LM Studio on this PC.
The service may retain or forward it. MCP listeners can see the titles that the
model gives its steps, or a fixed one, but not the text a step would type. The requester
receives the answer or summary. One look at an app may come first, after a question of its own. Then the
[text of that window](#text-of-a-window-for-models-without-pictures) goes to the service too, and to no MCP client. No
picture, audio, saved app notes, foreground hint or recap goes to this worker.
It cannot send input. It uses existing loopback endpoints with no extra
credential or file. `VAYUN_NATIVE_HANDOFF=0` keeps the prior route in the compatibility
build and turns off tasks from other agents in the build without Python.

Eligible Windows [typed Act and Guide](rust-migration.md#local-text-on-windows)
and MCP Handoff tasks can use the same local endpoints. The worker asks
before sending the goal. Guide can make up to 40 requests with the last 12 steps it
showed and window captions, whose reads are approved [as described above](#looks-of-a-guide), and only shows
steps. Act can send up to 40 requests including short captions and up to 12 recent actions with typed
text. A read can capture a foreground window locally. The image does not go
to the model. In the build without Python the
[text of the window](#text-of-a-window-for-models-without-pictures) goes there instead of a caption. Each read and input needs its own approval.
Local servers may retain or forward data. A bar follow-up can include
the previous request and summary. The bar can include approved app notes.
The MCP worker receives no previous turn, saved notes or initial app hint.
The client can see step titles and the result. Approval forms can show
proposed text, except in Private mode. These workers add no destination, credential or file.

With the additional desktop opt-in `VAYUN_NATIVE_HANDOFF_VISUAL=1`,
eligible Act tasks from an MCP client can use the same local window
image path as the bar. The first question names Ollama or LM Studio and
the model. After consent the local service gets the task goal, up to
12 recent steps including typed text and captions, and at most one
approved foreground image per request. Local servers can retain or
forward this information. Core removes the stored notes and foreground
hint before the visual worker receives the task. The image is excluded
from history and the client does not receive the PNG. The task summary
may describe visible information and goes back to its requesting client.
In the isolated native Windows package, the local visual planner can
propose checked sequences. Vayun shows the questions of a plan locally even when
client forms are enabled. Only a pending status goes to other listeners.
If you turn on **Ask in my MCP client first**, the client that started a task gets the text of some other questions
in its form, for a local or hosted model that sees windows. They name the model, the app, a place or a key. A question
with text to type, the name of a control or text found in a window
[stays in Vayun](mcp.md#where-to-answer-a-permission-question), and so does the one for the looks of a guide and every
question in Private mode, about a background window or after you changed the task. The model's own words for a step are
not in the form. Every connected agent gets them in the title of a step that you allowed.
The text and pixels obtained for the checks stay in memory on this PC.
In the compatibility build, enabling client forms can also send the
approval question, including text proposed for typing, to the requesting
client. The initial consent describes that disclosure.
The user must approve all reads, including the next read proposed locally
to verify a successful input. The check never takes a picture by itself.
This adds no network destination, credential or persistent file.

In the native Windows build a hosted task model also serves eligible MCP
tasks, see [above](#hosted-task-models-in-the-native-windows-build). In the
compatibility build this needs `VAYUN_NATIVE_CLOUD_HANDOFF=1`. Vayun checks for the main provider key on
the worker. Each task asks for sharing consent before the first request.
The worker reads the task credential again for an approved turn and sends
it as an HTTPS header to the chosen provider. The application never
looks up the Decision Model key for Handoff. Changing the active task
key in Settings cancels the cloud task. The destinations are fixed by
the built-in provider list, except for the address of your own server.

| Task provider | HTTPS endpoint |
| --- | --- |
| OpenAI | `https://api.openai.com/v1/chat/completions` |
| Anthropic | `https://api.anthropic.com/v1/messages` |
| Google | `https://generativelanguage.googleapis.com/v1beta/openai/chat/completions` |
| DeepSeek | `https://api.deepseek.com/chat/completions` |
| OpenRouter | `https://openrouter.ai/api/v1/chat/completions` |
| Custom server | `/chat/completions` under the address you entered |

In Act up to 40 requests may incur charges. Each includes instructions, the
model, the goal and up to 12 recent actions with brief results. This can include
typed text, keys, coordinates, app names, a window number, dimensions and
foreground status. In the compatibility build captures stay local, and this planner receives no image,
OCR output or accessibility tree. In the build without Python it gets
[pictures or the text of the window](#window-pictures-for-hosted-models) you approved. It disables redirects and automatic
retries, and goes through [your proxy](#a-proxy-between-this-pc-and-a-hosted-service)
if one is set. OpenAI requests set `store` to false. Provider policies
still apply. A list of running app names goes to the provider only after
its own question. Stopping cancels local work and cannot recall a request that
has already reached a provider. Only the originating MCP connection gets
the task summary. Other connections can still observe completion.

The [offline cloud preflight](../qa/bench_cloud_handoff.py) uses a fresh
temporary Vayun and WebView profile and a blank credential. It requires
five rejections with zero actions. Its local JSON report contains timings,
counts and resource measurements. It never saves the task or model output.
On Windows it also measures the time from stdin closure to process exit
and from exit to the client's completion notification. It stores durations
only. It does not save process handles, process IDs or absolute exit times.

The separate [live OpenAI check](../qa/check_cloud_handoff_openai.py)
requires explicit authorization, an OpenAI task credential and the
`--live-openai` flag. It sends one fixed text-only connectivity question
and the planner's instructions. It accepts one matching permission form
for that request and declines every other form. The temporary desktop
profile points at an empty driver directory. The check requires zero
desktop steps and matching replies from Handoff and task status. The
report contains timings, verification flags, counts and, on failure,
a fixed error category. It omits credentials, messages and provider
error bodies. The request can incur an API charge. Running the ordinary
test suites never runs it.

The [offline Demo benchmark](../qa/bench_remote_demo.py) creates an
isolated temporary app profile and WebView data. It writes timing,
step counts and process counters to the specified local JSON file.
The temporary directory is removed on normal exit. The separate
[synthetic bridge check](../qa/bench_native_agent.py) writes only counters,
timings and runtime labels under `build/`.

The development switch `VAYUN_NATIVE_AGENT=1` selects an in-process backend in a build from source without
`native-runtime`. In the installed Windows app it turns tasks off.
It does not change your saved settings. Drive asks before sharing a foreground
window image and a short caption with the requesting MCP client. Each proposed
input has a separate question. The exact input in that question is confined
to the overlay or the requesting client's private form. Other connected
clients see the waiting state. The requesting client may send images to its
own model under its own settings.

For a direct local task, Vayun asks before sending the goal, recent proposals
and short text results (including the process name and window dimensions)
to the configured HTTP Chat Completions endpoint on localhost, 127.0.0.1 or
[::1]. The native planner sends no image or API key and disables proxies and
redirects. A server on your computer can still forward or log what it receives.
MCP Decision settings remain separate and can send screenshots to the selected
provider as described below.

A read starts the Windows driver on demand. It is a second process of `vayun.exe`. The adapter checks
foreground window identity, geometry, focus and recent input through Win32.
It uses the driver for window capture and approved foreground input. It keeps
a digest and target metadata for revalidation in memory. The worker releases
the driver after a minute without commands. The general-purpose native
Agent remains a development option. In the compatibility build direct tasks,
voice, Private mode and background work use the Python bridge by default. The
build without Python has no bridge: it uses the workers above for all of them,
and this switch turns its tasks off.

The [optional local frame stream](mcp.md#local-frame-streaming-on-windows)
uses the existing Windows driver to sample an approved foreground window
up to three times. Only the last complete frame reaches the usual OCR
or image output. Earlier images are dropped before requesting another.
Their capture identifiers, geometry and fingerprints live only in the
read operation. There is no idle stream, recording or new network
destination. The MCP caller can receive the last image or text under
the same sharing rules. Vision still requires separate permission.
Stopping cannot retract an image already delivered to a client.

Windows draws its capture border around a window for the moment in which the
driver takes a picture of it. Vayun never asks Windows to leave it out. The
driver refuses a window whose program keeps it out of captures.

In a build with `native-runtime` the driver is a second process of
`vayun.exe` and starts no other program. It gets no key and no setting,
only the paths of the Windows, temporary and user profile folders. It
writes no file and no log and uses no network. It drops each picture after it handed it
to the app, and keeps only the place and size of the last 64. It ends with
the app. While it drags in a covered window, a blue cover lies over that
window. If the driver ends in the middle of such a drag, the app asks that
one window once to drop the press.

The Windows Settings check for an optional local model reads package
names and the shipped Python search path configuration. Unrecognized
installations retain the full runtime probe. The offline
[developer benchmarks](../qa/local-frames/README.md) use repository
images and a staged runtime. They retain timings, counters and an
output comparison digest, without capturing a user's desktop.

The optional [developer benchmarks](../qa/native-agent/README.md) write
`build/native-{python,rust}[-drive].json` and `build/driver-pipe-{python,rust,standalone}.json`.
They contain synthetic timings, counts and process resource samples. Temporary
profiles under `build/` keep the runs separate from desktop settings. Neither
benchmark reads window contents, types or connects to a model.

The [single-client performance check](../qa/visual-drive/README.md)
writes `build/session-single-{before,after,combined}.json` with the
executable digest, timings, task counts and aggregate process counters.
The published samples include filtered job statistics without computer
names, paths, application contents, typed input or credentials.

## Private Drive on Windows

An eligible MCP Drive worker uses the app name chosen in Settings.
It refuses whole-screen and unnamed reads, listings, inputs without an
app, other apps, and names with different capitalization. The name has to
match the Windows display name. A process nickname is insufficient.
The worker checks the current foreground window and driver binding
before capturing. These local checks can inspect the active window
title and process identity. After a further question they can look for the
app's window or Start menu entry to bring it forward or open it. No window
titles or other apps' names are returned to the caller. The setting identifies an app by name,
not a particular document, publisher or process ID.

After a local approval the calling MCP client can receive the selected
window's image, its [controls](#optional-rust-agent-on-windows) or text from Windows OCR, or image and text. Check that the intended
document is in front. The caller can pass its result to its own model.
Each input requires a new approval and must match the previous read.
With **Send input directly to controls (Windows)** on, the build without
Python reads and controls a background window of that app instead, with the questions and limits of
[directed background input](rust-migration.md#directed-background-input-on-windows). The client can then get
what other windows cover.
The native worker cannot request model credentials or use the Decision
Model, client approval forms or local frame bursts in Private mode.

Changing sharing or disabling MCP invalidates pending Drive steps and
their approvals. In-memory step IDs keep a late result from reaching a
replacement request. Even a failed settings save can cancel pending
work. The client must start a new Drive task. No new app file, external
destination or operating-system permission is required.

The [offline check](../qa/bench_private_drive.py) uses two fictitious
app names. It records timing, counts and worker resource data under
`build/`. It cannot send an approval or control a real window. The
[recorded comparison](../qa/windows-runtime/private-drive.md) contains
no request bodies, credentials or personal data.

## Windows setup and local previews

Windows builds include `bridge/openskydive_bridge/vayun_speech.dll`.
The existing voice session passes mono PCM to this library in memory.
It detects speech and uses the existing local model directory for
transcription. It opens no microphone or connection of its own and
creates no audio or transcript files. Voice permissions and the cloud
provider's existing audio and text handling still apply. This library
does not make a Cloud voice session local. In the `native-runtime` app the
same code is part of the app, which reads the speech models itself.

The same Windows library checks spoken commands, recent playback text,
numbers, confirmation answers and local pause state. These inputs and
the result stay in the existing process. For Chinese script comparisons,
Rust reads four OpenCC 1.4.2 conversion tables compiled into the speech
library. No converter process runs in the app. The policy has no file, audio
device, network or desktop input interface. For spoken comparisons, Rust normalizes text
locally using Unicode 15 tables. A request can contain at most 512 fields
and 1 MiB of unnormalized UTF-8, with at most 65,536 code points per field.
The comparison still accepts at most 64 KiB after normalization.
Action and answer labels stay exact. Partial speech is checked locally
for holding words and enough content to start early. The offline test
artifacts in `build/early-voice` contain synthetic phrases, timings,
code and test libraries. A failed comparison cannot authorize a step.
The existing live voice sharing and history settings still apply.
The local development checks use synthetic words and report timing,
memory and fixed test fingerprints in `build/voice-policy`. They do
not collect a microphone recording or the user's spoken commands.
Maintainers can regenerate the text tables under `native/speech/t2s` with
a pinned local wheel. The conversion check uses synthetic inputs in
`build/voice-t2s`. A Windows build archives known old OpenCC files under
`build/speech/retired/<sha256>` before removing those copies from the
generated runtime. It refuses unknown files, links and changed contents.
The Unicode tables in `native/speech/unicode` are generated from the
local development interpreter. Offline parity tests and a development
backup of the replaced adapters use `build/voice-unicode`.

When you speak during a reply, the same library checks microphone
levels and lowers or interrupts playback. Each session holds its own
playback clock and flags in memory. This adds no permission or network
destination. A Windows upgrade removes the bundled `voice_overlap.py`.
Development checks use generated audio and phrases. They save test
results, timing and resource measurements in `build/voice-playback`
and a copy of the previous development program and its bridge modules
in `build/vision/beforeVoicePlayback`. These copies contain no recordings.

The Windows build uses the same package registry for the pinned Sherpa
2.0.4 wheels. The two pinned C API and ONNX Runtime libraries move from
the Python package into `bridge/windows-speech/lib` in the full Windows app.
The installer removes the old DLL copies, Python binding, its sources
and bytecode, and the unused C++ API DLL on upgrade. The loader verifies
both files on use. No new network access or voice permissions are needed.

The build places the pair in `build/windows-speech/lib` and archives
retired generated files in `build/speech/retired` by content hash.
Offline comparisons store counts and timings in `build/speech-layout`.
The [offline Drive test](../qa/bench_quiet_drive.py) uses a temporary
profile and records synthetic timings and process counters in
`build/quiet-drive`. It sends no step to a device or model.
The previous development binary and bridge modules are kept in
`build/vision/beforeSpeechLayout`. No user cache, recording or locally
downloaded model is archived.

The [Windows voice ledger](../native/speech/src/budget.rs) receives
timestamps, costs, a spending limit and the existing ledger path.
It uses the same local file, with no additional log, network permission
or change to when audio is sent. Temporary offline checks use synthetic
records in an isolated directory. The build keeps timings, test reports
and resource counters in `build/voice-budget` and a copy of the previous
development executable and bridge modules in `build/vision/beforeVoiceBudget`.

The Windows package excludes the Linux X11 and Apple silicon MLX
modules. An upgrade removes only their old bundled copies from the
installed bridge directory. The source files remain in the checkout.

The Private mode chooser reads the existing Windows driver's application
catalogue with global input disabled. The chooser keeps only the distinct names
of running apps, in catalogue order. It does not ask for window summaries,
screenshots or input. Choosing an app keeps the existing one-app policy.

The desktop remembers the last eight task IDs and whether history was
permitted when each started. Those IDs stay in memory. Enabling Private
mode or turning history off revokes any pending history write. The overlay
also suppresses the record for a task started in Private mode. Ending
Private mode cannot restore a revoked permission for that task or a
follow-up. A continuation without a matching task ID is omitted even if
the newest unrelated task allowed history. The on-disk format is unchanged.

An eligible [Windows Dry run](rust-migration.md#local-dry-run-on-windows)
from the bar asks before sending text to the selected Ollama or LM Studio
service on this PC. Review the provider, model, selected note count
and any previous request and summary. The service can keep or forward
the text. A correction or resume asks again. Stopping cannot recall a
request already sent. The planner receives no picture
or audio from the desktop. It may ask for one look at an app. If you
allow it, the service gets the [text of that window](#text-of-a-window-for-models-without-pictures) once,
or a short caption with `VAYUN_WINDOW_CONTROLS=0`. It shows a text
reply or the steps: the app, the kind and the model's title, or the text that a step without a title
would type. A live voice conversation that reads steps out gets the title or a fixed one, never that text. No proposed action runs.
It uses existing loopback endpoints and adds no file or credential.
Use `VAYUN_LOCAL_PREVIEW=0` to opt out of this default worker.

On Windows, `VAYUN_LOCAL_PREVIEW=1` opts eligible **overlay** Dry run and
Guide requests into a local Rust planner. It first asks to send your task
and short app captions to the configured Ollama or LM Studio service on
loopback. It asks separately before each read. This route sends no captured
pixels or OCR text to the planner and performs no proposed input. Trust the
local service separately, including how it handles logs or forwards prompts.
It never uses the cloud switch. If Dictation supplies text to this preview,
the Rust planner receives only the submitted text from the bar. It does
not open the microphone or get an audio stream. The same consent and
read limits apply on each eligible follow-up. Private, background, live
voice and ineligible follow-ups retain their regular task handlers.
A scope or model change cancels the preview. A refusal never starts a replacement
task. This feature adds no file on disk.

On Windows, a request typed in the bar can include [saved app notes](rust-migration.md#app-notes-on-the-windows-bar),
with a local, hosted or custom task model. They are the notes of an app that the
request names and of the app that was in front of the bar. To find the latter,
Vayun reads the description or file name of that window's program on this PC, if
there is a note to send. A program on a network drive gives only its file name. Vayun
uses this only to choose the notes, and sends, logs and keeps none of it. The
question says how many notes go with each request, and to which provider and
model. Only the selected notes go in the model's
user message, separate from the goal. The model may quote them in its
response. A selected note that may hold a key, a file path or your account name
stays on this PC. Vayun then ends the request before its question and says why.
Switching off sharing or removing a selected note drops the
selection before the next model request. It cannot recall an earlier
request. The provider may retain data or forward it. This uses
the existing notes file and the endpoints of the chosen model. No new file,
credential or permission is needed. A Background task gets notes by the same rule. In Private mode only those of the
picked app go along, with every request, and the app in front has no say. MCP tasks
and the Classic agent get no notes, and **Never send notes** applies to every model.

Some Windows Rust input questions include a warning about a possibly
sensitive action. The check runs locally on the proposed input and
step title. A numbered OCR target can also use the matching line from
the already approved window read. A click or drag at plain coordinates
uses the lines around its points in that same read, and its question says
when no text is known there. A step of a plan also uses the steps before
it and whether the read shows a password field. The question of a local
plan gives that reason in fixed words. The check does not read other windows,
request another capture or add the OCR line to the prompt. When the
MCP client handles approval, the same warning can appear in its form.
On the bar, a warned action needs full-panel review. No extra data
file, service or permission is needed. Review the action
itself even when no warning appears.

If you [revise an active task](rust-migration.md#changing-a-local-instruction)
from the Windows bar, also one in Private mode or one that an MCP client handed over, review a fresh question before the model receives
the updated request, any prior request and summary, and up to 12 recent
actions. Act history can contain typed text. A pending action is discarded
and any new window read needs separate permission. A change cannot grant
input permission or reuse a previous image. This adds no stored file,
destination or device access. The client of a task that you changed gets no more of its questions, steps and answer,
only whether it works, waits, is paused or is over. An MCP client cannot send a change.

Choosing **My language** adds a fixed
instruction naming your preferred answer language to the model
request of the Windows task planners. The planner checks
the setting on the first request and each follow-up. It cannot reuse
the same worker across language changes. Tasks started through MCP do
not receive the preference. On Automatic, and for a task started through MCP,
Vayun looks on this PC at the letters of the request. The instruction then names
Chinese, Japanese, Korean or Thai, or says that the request is in none of the first
three. A request it cannot place adds no instruction. This adds no destination or permission.

In the isolated Windows package by default for a model that accepts images, and
elsewhere with the experiment `VAYUN_LOCAL_VISUAL_AGENT=1`, Vayun can use a
[local visual model for a new Act task](rust-migration.md#local-visual-act-on-windows).
When using Dictation, the local Act and Dry run planners get the submitted transcript.
It does not start the microphone or receive audio. Cloud voice can stay on beside
it and still sends what you say to its own provider. Only a voice whose switch was
clicked in the same moment, and that has not begun to open, ends as the task starts.
The first prompt names the model and asks to share the goal and up to
12 recent steps, including proposed typing and captions. Each image
request asks separately to capture and send **one named foreground window**.
A read identifies the app by name. It captures whichever window of that
app is in front when the bar returns focus, including a different window
of the same app if you switched while deciding. Decline if the intended
window changed or you are unsure. A subsequent input is bound to the
specific observed window and rechecks its pixels. Pixels may include
private information. Review the window and destination before allowing. The latest
PNG goes to the configured local Ollama or LM Studio service on loopback
once. A local service can log or forward data. Use a service you trust.
Vayun keeps the image out of planner history, task events and files.
It sends no OCR results, API key or captured image to a hosted provider
on this route. The proposed input needs a separate approval. Existing
task history preferences still apply to the task itself.

When the local model proposes a [checked plan](rust-migration.md#checked-plans-on-the-windows-bar),
Vayun asks separately to capture the foreground window and recognize its
text on this PC. The first check verifies all targets against the exact
image shown to the planner. A further local check follows each approved
input or planned wait. During a wait (up to ten seconds), the worker
keeps the existing checks for user activity, without taking additional
images or calling the model. When the timer expires, Vayun asks before
reading the window again. A pause or edit cancels the timer.
These checks keep OCR lines, temporary target numbers and window
fingerprints in memory. They send no image or recognized text to the
planner. Each input still needs its own approval. After the last check,
another question asks before sending a new image to the local service.
The service can see recent actions, including typed text and short
verification messages. Pausing or changing the task discards the queue.

The [local overlay follow-up](rust-migration.md#local-overlay-follow-ups)
asks again before sending the previous request and summary along with
your new goal. This goes to the same local service. The two prior text
fields can contain sensitive information. The new turn sends no previous
images, window text, notes or permission.

<a id="bar-conversation"></a>
The bar's worker keeps the last conversation in memory so that a later
request can go on from all of it. It keeps each request, how it ended, its
mode and the title and app of each step that ran, or that you did in a guide, for up to eight requests:
the last one with up to 16 KB for the request and 20 KB with its result, and
6 KB for those before it. Beyond what a request or its result says, it keeps no typed
text and no window text, and never a picture. Nothing is written to disk. The question for the next
request says when earlier requests or step titles go along. If you changed
the model since, the question also names the model that had the conversation,
and the new model gets nothing before you answer. A request that you stopped or
declined, that failed or that no model could take is kept like the others, so you
can go on from it, and the question asks again.
A request in the bar that does not go on from it or a switch to Private mode forgets it,
also for a task that is still running then, and so does closing Vayun. A web page in the overlay can only name the last
request and its result. It cannot add to them or change them. Private,
background, Classic, Drive and MCP tasks keep no conversation. There is no
new destination.
The [offline comparison](../qa/bench_local_follow_up.py) uses fixed
synthetic text, no approval or provider and a temporary empty profile.
Its JSON contains timings and process counters, without conversation text.

The [offline request check](../qa/bench_local_visual.py) reads a bundled
setup illustration and writes sizes, timings and process counts to the
chosen JSON output under `build/`. The plan comparison uses synthetic
OCR rows and saves a separate `.failed.json` diagnostic if transient
process counts fail the check. A copy of the previous development test
host is retained in `build/local-plan/baseline-host` for comparison.
It never captures your screen,
contacts a model or stores a request body. The
[measurements](../qa/windows-runtime/visual-agent.md) include numeric
results and resource logs.

The scripted Windows overlay Demo never needs a model or desktop input.
In a silent Demo, stored background input and early voice preferences
can remain on disk without starting a driver or voice provider. The
timed script receives no provider configuration, key or working directory.
These preferences stay in effect when switching back to a real model.
The Windows Rust MCP Demo Drive simulator has no capture or input
capabilities. It returns a scrubbed description of each simulated step to
the calling client and keeps task-local hashes of targets and simulated
inputs in memory to prevent accidental repeats. The change to selective
confirmation is confined to this simulator.

During a native Drive read of a named app, Vayun checks already approved,
scrubbed text for explicit verification and rate limit notices. It records
only the requested app and a retry deadline in the task for this review.
The pause reason uses fixed wording and an optional wait in seconds.
There is no extra capture, model request, file or network destination.
[Drive selection](rust-migration.md) describes the defaults and rollback.
With both `VAYUN_NATIVE_HANDOFF=1` and `VAYUN_NATIVE_HANDOFF_PREVIEW=1`,
eligible local Dry run and Guide tasks request planning consent and a separate
approval for each read. Only the task and short text results go to the
configured loopback model. The first input suggestion ends the preview.
The app never types the proposed text or echoes it in the preview.

On packaged Windows, Rust checks the task model, the installed provider
list and the native libraries beside it. No other process starts.

A Windows build made from source without the `native-runtime` feature starts
a separate Python process that loads the remaining agent dependencies.
It receives selected system and cache paths, local model options and the
background-input setting. The app clears inherited variables before passing
these settings. No provider key, model name, server address or policy is
passed to this process. Import failures return a generic explanation.
Settings can request just the local tool status.

Only an explicit `--ping` requests a model response from the configured task
provider. The Windows request skips redirects and retries, and goes through
[your proxy](#a-proxy-between-this-pc-and-a-hosted-service) if one is set. The
check says where that proxy is set, not its address or password. It never
uses the Decision Model key. The check does not store keys or response bodies.

Windows speech setup checks the installed speech libraries locally. A build
without `native-runtime` checks the interpreter and package files in
the checkout's `.venv` instead. Neither starts an interpreter to show status. When the user chooses Download, Windows speech setup fetches the
existing pinned assets from GitHub over HTTPS. Redirects may go to
`release-assets.githubusercontent.com` or `objects.githubusercontent.com`.
[Your proxy](#a-proxy-between-this-pc-and-a-hosted-service) is used if one is set.
The app checks the size and SHA-256 before extraction. It uses the existing
`~/.cache/vayun/voice/download.lock` and temporary `fetching-rs-*` folders
under the same directory. An incomplete model moved aside during repair
is kept under `preserved-fetching-rs-*`. Configured overrides are read-only.
No audio, credentials or desktop content are sent during setup.

The [Windows runtime checks](../qa/windows-runtime/README.md) use generated
application names and a fixed Demo task. Reports under `build/` and
`qa/windows-runtime/` contain synthetic timings and aggregate process counters.
The checks use a disposable profile and do not enumerate the user's windows.
The [offline diagnostic comparison](../qa/windows-runtime/diagnostics.md)
stages the candidate's listed Python modules and provider catalogue under a
temporary directory in `build/` and removes it after the worker exits.

## Windows pixel library

The Windows installer packages `bridge/openskydive_bridge/vayun_vision.dll`.
The library works in the agent process. For an authorized observation, pixel checks receive
decoded RGB buffers and coordinates. Checks for a changed control or new
text also receive normalized text, a copy with numbers masked and line
positions. Rust borrows these inputs during the call and returns numeric
results, including which line triggered a warning. The worker uses its
own copy when displaying a reason. The library has no capture or input
interface. It saves no images or text and adds no process, network
destination or permission. The worker still performs its normal focus,
approval and human intervention checks.
Failure to load the matching library stops these checks. No substitute
image backend is selected.

## The Windows driver

The program that captures windows and sends input on Windows is part of `vayun.exe`. The app starts a second
process of its own file for it. The installer has no other program for this, no Python, no .NET and no script. The
driver is not unpacked or copied anywhere, and Doctor does not test it.

## Windows package contents

The installer holds ten files: `vayun.exe`, `vayun-mcp.exe`, `LICENSE`, `NOTICE`, `THIRD_PARTY_LICENSES.txt`, and
under `bridge` the provider list `providers.json`, `vayun_speech.dll`, `vayun_vision.dll`, `onnxruntime.dll` and
`sherpa-onnx-c-api.dll`. The build stops when a different file would go into it.

**The build** of the installer (not the app) downloads one file more than Cargo and npm do: the pinned wheel
`sherpa_onnx_core-2.0.4-py3-none-win_amd64.whl` (18 MB) from `files.pythonhosted.org`, over https and without an
account or key. It checks the size and the SHA-256 and takes the two speech libraries out of it. That server sees the
address of the computer that builds. The checked libraries stay in `build/windows-speech`, so later builds
do not ask it again. See [Build the installers](building.md#windows-setup-exe).

## Windows upgrades

Versions before this one carried a Python runtime and a separate C# driver. When a newer version is installed over
one of them, or updates it, the [installer](../src-tauri/windows/installer-hooks.nsh) removes these in the installation
folder:

- Vayun's own Python files in `bridge\openskydive_bridge`, by name.
- The four driver programs and two lists in `bridge\windows-driver`, and the helper in `bridge\screen-stream-win`, by
  name.
- The whole folder `bridge\runtime`: Python, its packages and **everything you added to it**, such as PyTorch for the
  [local model](local-model.md#with-the-installed-app). No part of Vayun reads it now. It holds about 400 MB, or several
  GB with PyTorch. If you want to keep something from it, copy it before you update.

For a link in `bridge\runtime` only the link goes, not the folder it leads to. A file that another program has open
stays until the next update, or until you uninstall Vayun.

An app installed elsewhere has its `bridge` folder there instead. Settings, keys, history and downloaded models are
not in this folder and stay. The cleanup uses no network connection.

While Vayun is built from source, files that an earlier build left in `src-tauri/target/release/bridge` go to
`build/retired`. Nothing in them is read or deleted.

## Windows test runner

The [native dependency stager](../scripts/stage-windows-native-deps.ps1)
can read an earlier local development package and write a separate
`build/native-deps-N` folder containing two verified speech DLLs. It uses a fresh work directory alongside that
folder. A failed staging pass can leave that directory for inspection.
No helper is launched and no network request is made.

During development, the [Rust job runner](../native/guard/README.md) and
`scripts/test_windows.py` write aggregate resource counters to
`build/windows-test-resources.csv` at each command boundary and every five seconds. It records
local timestamps, the suite and state, elapsed time, the test job's process count, CPU time and
peak committed memory, and overall Windows memory, process, thread and handle counts.
At 512 KiB the next command moves the log to `build/windows-test-resources.previous.csv`,
replacing the previous copy. The files stay local. They contain no command lines, task content,
credentials or screenshots. The installed app does not run this monitor.

The opt-in `mcp-profiler` build emits one diagnostic record on stderr at shutdown
only when `VAYUN_MCP_PROFILE=1`. It counts each phase and retains its first 256
durations in memory. The paced offline runner with `--instrumented` saves those
numbers, executable hashes and process measurements in `build/mcp-instrumented.json`.
Reviewed timing samples and resource totals can be checked into `qa/profiler/`.
The timing record contains no paths, messages, tokens, task identifiers or images.
The optional hub timing test uses a temporary listener on 127.0.0.1 and synthetic
requests. Neither measurement sends data to an external service.

The opt-in `release-sample` check uses the same temporary setup for one
Drive and one Handoff scenario. It stores timings, process counters, a file
size and an executable hash in `build/mcp-release-sample.json`.

The optional `calls` profile creates temporary settings and endpoint files under
`build/`. Its fake app authenticates native clients on 127.0.0.1. It writes
`build/mcp-calls.json` with executable hashes, counts, timings and process
measurements. The [comparison script](../qa/compare_mcp_calls.py) reads saved
paired reports and writes `build/calls-<prefix>targets.csv` and
`build/calls-<prefix>metrics.csv`. Archived [measurements](../qa/calls/)
omit paths, messages and credentials. No desktop capture, provider call, new
permission or change to Windows security settings is involved.

The optional `handoff`, `drive`, `decision` and `launcher` suites use synthetic
tasks, temporary settings, disposable endpoints under `build/` and a test socket
on 127.0.0.1. They use Windows process counters to follow the launched clients
and their descendants. The normal paced trials write `build/mcp-release-sample.json`.
The [cutover comparison](../qa/cutover/) archives only timing and resource
measurements, counts, executable sizes and hashes. The separate high-frequency
`--stress` comparisons write `build/mcp-{handoff,drive,decision}-rust.json`
and read archived Python measurements. The app in these tests fabricates
status replies and images. Tests send no model requests or desktop input.

Cargo stores public tool descriptions, schema fragments and provider variable
names in its build output directory. No settings or secrets are embedded.
The optional Windows launcher builds `src-tauri/target/release/vayun-mcp.exe`
and uses the desktop command's authenticated loopback endpoint, permissions
and settings. Paired developer tests write
`build/{drive,handoff,decision}-paired-{prior,native}.json`. The Decision pair
requires `--decision`. [Archived measurements](../qa/launcher/) use synthetic data and
contain timing and resource counters, executable hashes, command fingerprints, synthetic
choice indices and job summaries. These reports never contain a screenshot or a provider key.

A [session diagnostic](../qa/profile_mcp_session.py) records only timings, process
counters and an executable hash across synthetic tasks. It writes
`build/session-{before,combined,after}.json` or the corresponding `session-handoff-*`
file. New paired reports share a random ID for that run so a partial retry cannot
mix samples. The [target comparison](../qa/compare_mcp_launch_targets.py) writes
`build/mcp-<prefix>targets.csv` and `build/mcp-<prefix>higher.csv`.
[Archived results](../qa/latency/) include the synthetic reports and test job totals.
These checks add no provider, persistent profile data, permission or network destination.

The [phase comparison](../qa/windows-runtime/phase-bench.md) starts two unpacked builds in Demo or against a scripted app
on 127.0.0.1. Each run has a settings folder under `build/` that is deleted afterwards. It writes one JSON file per build
into the folder the developer names: timings, process, GPU and connection counters, file sizes and digests, the Windows
build number, the number of processors and the memory size. It reads the TCP table of the computer and keeps only how
many connections belong to the processes it started. It saves no address, path, user name or computer name, and it sends
nothing anywhere. The desktop app itself makes sure at every start that its folder
`%LOCALAPPDATA%\com.jirawatp.vayun` exists. On a PC that never had Vayun, that folder stays behind.
The installed app does not contain the phase comparison.

The standalone Windows launcher can query its own profile directory with a
query-only process token when a client supplies a custom location. It closes
the handle immediately after the lookup and uses the path in memory for
redaction. Default and unusual paths use the Windows known-folder resolver.
The build generates `OUT_DIR/mcp-variables.rs` from public provider variable
names. It does not put the values into the generated source.

The offline [discovery check](../qa/bench_mcp_discovery.py) creates a temporary
directory under `build/` and records process counters, timings and executable
hashes in `build/mcp-discovery.json`. It stops after tool discovery, before
opening the local endpoint file. [Archived results](../qa/response/) include
synthetic task timings, process counters and guard totals. These changes add
no installed files, permissions, provider calls or network destinations.

During normal use the native Drive preview reads existing settings before advancing a plan.
It holds opaque request IDs, the current plan and a window observation in memory. A visual
check temporarily decodes the PNG and keeps its digest and window title for comparison.
The proxy uses the existing [decision model permissions and destinations](#decision-model-for-mcp-plans).
The app sends the permitted evidence to the selected provider. The native proxy never reads
decision credentials. A regular observation or action can still return screen text and images
to the initiating client. This change adds no app files, permissions or network destinations.

## First launch and boundaries

Vayun starts in **Demo** with scripted responses, no model and no desktop actions. Confirm All, risk checks
and pause on input are enabled. The microphone, cloud voice, voice approvals, task history, MCP and
update checks start off. Switching to a real model changes what the agent can see and do. Confirm All
covers proposed actions. It does not promise approval before each model request or background read.
Keep Confirm All on. A canvas can redraw a paid button under the same coordinates without exposing
an accessibility label. With Confirm All off, the risk check can miss those clicks. Inspect the
current target before accepting an action, even if the proposed title sounds harmless.

The bundle ID and keychain service are both `com.jirawatp.vayun`. Vayun does not import openSkydive
settings or keychain entries. Provider environment variables can still be shared in a real session.
A bridge launched from the app in Demo or with the [read-only task policy](task-policy.md) receives a
limited environment without provider keys, Python path overrides, tracing variables or inherited HTTP proxies.
The restricted profile also prevents the app from opening its MCP listener, recording history or polling updates.

On Windows a [Job Object](https://learn.microsoft.com/en-us/windows/win32/procthread/job-objects)
bounds the lifetime of the Demo and restricted bridges and workers created in the job. The app attaches
it after process creation, before sending any task. If attachment fails the app stops that bridge.
Closing the job ends associated processes. This cannot prevent a process from reading files, opening
network connections or reaching the desktop. Neither the job nor Private mode provides an OS sandbox.
Use a disposable VM with synthetic files, no shared clipboard and blocked egress when testing untrusted tasks.

The [Windows scripted preview](building.md#windows-demo-preview) runs a fixed, simulated export
in Rust. Opening the executable directly uses the same restricted entry point as the launcher.
It ships without Python or desktop helpers. Its overlay has no settings writes, credential
commands, history storage, microphone, model connection, real desktop actions, update watcher
or MCP listener. Use made-up requests only. WebView2 is still a system component and the
preview does not apply an OS network sandbox.

Treat instructions inside web pages, screenshots and documents as untrusted data. Check the application,
recipient, amount and exact operation before authorizing a send, transfer, purchase, deletion or settings
change. Deny unexpected requests. Press Esc twice to stop. A stopped task cannot undo an action already sent.

## Model providers

- **To the model provider you pick:** your task, and the screenshots and accessibility text of the apps the
  agent works in. In [Private mode](private-mode.md), only steps that pass the check run. Those steps read
  screenshots and accessibility text from the one app you share. Code written to get past the check is not covered; see
  [what Private mode does not guarantee](private-mode.md#what-private-mode-does-not-guarantee). With Ollama or LM Studio, model calls stay on your computer.
  Outside Private mode, a task's first request also carries the names of the apps running then (each with its other
  names and its number of open windows, not their window titles), and, when the request names one app, that app's
  accessibility text, read before the model asks for it. On macOS, with Cloud voice, a closed app a spoken request
  names may be opened for that read (`VAYUN_OPEN_FIRST=0` turns this off).
  The Windows build without Python sends the names of running apps, or text of an app, only after a question for just that.
  [Its own section](#hosted-task-models-in-the-native-windows-build) says what goes there.
  Only the provider you select gets these requests, at the address below, with the key from the variable named beside it:

  | Provider | Address | Key |
  | --- | --- | --- |
  | OpenRouter (optional) | `https://openrouter.ai/api/v1` | `OPENROUTER_API_KEY` |
  | Anthropic | `https://api.anthropic.com` | `ANTHROPIC_API_KEY` |
  | OpenAI | `https://api.openai.com/v1` | `OPENAI_API_KEY` |
  | Google | `https://generativelanguage.googleapis.com/v1beta/openai/` | `GEMINI_API_KEY` |
  | DeepSeek | `https://api.deepseek.com` | `DEEPSEEK_API_KEY` |
  | Ollama | `http://localhost:11434/v1` (your computer) | none |
  | LM Studio | `http://localhost:1234/v1` (your computer) | none |
  | Custom server | the address you enter | `VAYUN_API_KEY`, optional |

  OpenRouter passes a request on to a company that runs the model you chose. For the OpenRouter example, `qwen/qwen4-35b-a3b`, Vayun names
  the companies to try first (PrimeIntellect, Inworld, DeepInfra). `VAYUN_HOSTS` names others, or `default` none.
- **Early start** (off by default; **Settings → Privacy and safety → Start while I am still speaking (experimental)** turns it
  on for Cloud voice, and `VAYUN_EARLY_START=1` for a bridge run without the app) sends your task model the words
  of a sentence while you still say it, from its first three words on, when no task runs. This includes words meant for
  somebody else in the room: whether they were a request is decided only at the end of the sentence. On macOS, and on
  Windows with a realtime task model, the bridge also reads the window in front at once and names that app to the model. The window's text goes to the model only after
  the sentence proved to be a request. The model can ask to read an app before then, as in any task. When the
  sentence is over while the model still answers, it is asked again at once with the whole sentence. After a click that
  changed nothing, a "done" is asked about once more. With OpenRouter, an answer that takes over three seconds is asked for
  a second time. These requests go to the same provider and are paid for like any other.
  **In the Windows build without Python your task model gets nothing before the sentence ends.** Half a sentence reads
  no window, takes no picture and opens no question. If it was no request, your task model never hears of it. The voice
  service gets the same as without early start.
- **A custom server** receives the same model requests, and `VAYUN_API_KEY` if it is set, at the address you enter.
  The address is kept in `settings.json` on your computer.
- **The Qwen brain** is off by default. Only **Settings → Models → How tasks run → Another realtime model → Qwen Omni (realtime)** turns
  it on in the app, never another agent, a shortcut or something said; it cannot be picked without the DashScope
  variables below, and it is never used in Private mode, where your configured model runs, or in Demo. A change applies from the
  next task, and the panel shows which model a task uses. The app then hands `DASHSCOPE_API_KEY`,
  `DASHSCOPE_REGION` and `DASHSCOPE_WORKSPACE_ID` from your environment or login shell to the bridge it starts; they
  are not written to any file. A bridge run on its own (QA) is turned on by `VAYUN_BRAIN=qwen-omni` instead.
  It replaces the jiuwen agent's configured model for desktop tasks. Each action of a task then sends
  the request and what the action read back, the app's window tree as text and a screenshot of that app's window,
  to the selected Alibaba Cloud workspace at `{workspace}.{region}.maas.aliyuncs.com` over WebSocket
  (`qwen3.8-omni-flash-realtime`, `DASHSCOPE_API_KEY` in the Authorization header, `DASHSCOPE_WORKSPACE_ID` and
  `DASHSCOPE_REGION` as for Cloud voice). Each screenshot rides on 0.2 s of silence, because the realtime API takes
  pictures only with audio; no microphone audio is sent by the brain. Every action still runs through the jiuwen
  agent's computer-use tool and asks first as any model's would. Spending stops at `VAYUN_BRAIN_CAP_USD`
  (3 dollars by default) per bridge run.
- **My language**, when you pick one in Settings → Appearance, goes only to providers you already use: its name with
  each request to the task model's provider (and to the Qwen brain), and a language hint to GPT Realtime, OpenRouter
  or Gemini when you turn Cloud voice on. On Automatic nothing is sent. A task another agent starts through MCP goes
  without it. The choice is kept in `settings.json`.
- **Streaming: Gemini Live for the actions** (experimental) is off by default. On Windows it never shares a session
  with the voice. Each step of a task opens one that gets [what the question names](#window-pictures-for-hosted-models)
  and none of your speech. On macOS one session serves the voice and the actions with **Gemini** as the voice, and what
  this item says about that session holds there only. Only
  **Settings → Models → How tasks run → Streaming**, or **Streaming** on the voice page of setup on Windows, turns it on in the app, never another agent, a shortcut or something
  said. It cannot be picked without a Gemini API key or on Linux, and it is never used in Private mode or Demo. While it is picked,
  the app hands `GEMINI_API_KEY` from your environment, login shell or keychain to the bridge it starts, for typed tasks
  too and whichever voice you use. A key you paste there is kept in the system keychain. A bridge run on its own (QA) is
  turned on by `VAYUN_BRAIN=gemini-live` instead. The session that Cloud voice opens with Google then also chooses
  the desktop actions. For each action Google gets the request, the window tree of the task's app as text and a screenshot of that window, beside your speech. The two
  picture switches of Cloud voice do not limit these screenshots. A typed task opens the session too, without microphone
  audio. Only your own speech can start, change, stop or approve a task: the bridge refuses these calls when they come
  from a turn about the screen. The actions stop at `VAYUN_BRAIN_CAP_USD`, and the voice has the hourly limit
  described below. With early start on (not in the Windows build without Python, where the actions wait for the end of
  the sentence), Google gets the names of the running apps with your
  first words, and the text and picture of the window in front only after the sentence proved to be a request. Up to 35
  seconds of the sentence you are saying are then kept in memory.
  When a sentence that started a task early ends, Google gets the text that your computer's recognizer heard. The audio is sent a second time only when
  that recognizer heard nothing, or when the sentence has an amount, an account or a number of three or more digits. If
  Google returns no transcript of a sentence with such a number, the task pauses, reads the number back and waits for your yes.
- **Local Qwen4 with a short prompt** (experimental) is off by default, and there is no switch for it in the app: a
  bridge is started with `VAYUN_BRAIN=qwen4-local`. It sends the request, window text and screenshots to the
  model server at `VAYUN_API_BASE`, and only an address on this computer is accepted. Cloud voice, when it is on,
  still sends what you say to its provider.
- **Your keys** stay in the system keychain (or your environment) and go only to the provider they belong to. The
  keychain is Keychain on macOS, Credential Manager on Windows and Secret Service on Linux, and the entries are
  under `com.jirawatp.vayun`. Vayun can replace a saved key but never deletes one: remove it in the
  keychain itself. Each key the app looks up (up to 64) stays in its memory until it closes, also after you
  replace it, so that text the app sends or writes to its error output shows `[redacted]` in its place. No key is
  looked up for this alone.
- **Setup on Windows and Linux** looks for every listed provider's key and shows the variable's name and where the key was
  found, never the key. **Check again** reads those variables again, and the ones Qwen and a custom server need: from your
  user and system environment variables in the Windows registry, or from your login shell on Linux. Nothing is sent.
- **A Cloud voice key** goes to its provider only while Cloud voice is on (with Streaming, the Gemini key also goes to Google for each task). The app looks a provider's variables up in your
  environment, login shell or keychain when **Voice** or the setup window's voice page shows that provider, and when it
  starts the bridge with that voice saved. It looks up the Gemini key also when no voice is picked, at that start and as you open the bar. It hands them to the bridge after you click **Use this key**, **Save key** or,
  in setup, **Save and continue**, and a Gemini key you gave the app also when no voice is picked, except in Private mode. Your task model's key also works for the same company's voice.
  The bridge sees every variable the app itself was started with, whatever you pick. The `native-runtime` app on Windows
  has no bridge: it reads the key itself as voice connects and gives it to that provider only.
- **The speech models for Cloud voice** are downloaded from `github.com` (which redirects to GitHub's file servers) when
  you click **Download**, and at no other time. The request has no key and nothing about you or your tasks. The files are
  kept in `~/.cache/vayun/voice`, with an empty `download.lock` that keeps two downloads apart.
- **The setup check** (`--doctor`) sends nothing to a model unless you add `--ping`. It then sends the selected provider
  one short fixed request with your key ([setup check](setup-check.md)).
- **Notes for one app** stay on your computer, in `app-notes.json`. An app's notes go to the model provider with a
  request that names the app or, on macOS and Windows, when that app was in front as you last opened the bar. In Private mode the shared app's notes go
  with every request, and no other notes are sent. **Settings → Notes for one app → Never send notes**
  stops all of them.

## Permissions

- **Accessibility and Screen Recording on macOS** go to **Jiuwen CUA** (`com.openjiuwen.cua`), the computer-use helper
  that the agent works through. Accessibility lets it read the text and controls of your apps, and click and type in
  them. Screen Recording lets it take pictures of windows and of the screen.
- **Screen Recording for the screen stream on macOS** is a second, separate permission. macOS lists it as
  `VayunScreenStream`. It is asked for only when the area mode of `watch_and_click` first needs it
  ([the screen stream](local-model.md#the-screen-stream-macos)).
- **Microphone and Speech Recognition on macOS** go to Vayun. Dictation needs both, and Cloud voice needs the
  microphone. macOS asks the first time you use them.
- **Windows and Linux** have no permission for Vayun to request for reading the screen, clicking or typing. On
  Windows, voice depends on the microphone settings of the system.

## Files Vayun keeps on your computer

In the full app, `VAYUN_HOME` redirects the configuration and data files below.
The separate Windows Rust Demo ignores that override and uses in-memory defaults.
WebView2 data and the movable bar and mascot positions (`bar-spot.json` and
`mascot-spot.json`) use the separate `%LOCALAPPDATA%\com.jirawatp.vayun.demo` profile.
An older preview's `%LOCALAPPDATA%\Vayun-Demo` settings are left alone.
The WebView stores the voice sound preference (`vayun.voiceSound`) in `localStorage`. If you change
the language of the Settings window, it stores only `en` or `th` under `vayun.settings.language`.
This choice is separate from the language for tasks and speech. `VAYUN_HOME` leaves both WebView
storage and the system keychain in their usual locations.

**Search settings** filters menu names and built-in keywords on your computer. It never searches
text you entered, including task history, app notes and form fields. The search stays on your device.

Vayun's own files are in its application data, a folder named `com.jirawatp.vayun`:

| System | Folder |
| --- | --- |
| macOS | `~/Library/Application Support/com.jirawatp.vayun` |
| Windows | `%APPDATA%\com.jirawatp.vayun` |
| Linux | `~/.config/com.jirawatp.vayun` for `settings.json`, `bar-spot.json`, `mascot-spot.json` and `mascot-spritesheet.png`, `~/.local/share/com.jirawatp.vayun` for the rest |

| File | What it has |
| --- | --- |
| `settings.json` | Your choices in Settings, the mode you last picked, where you left the Cloud voice switch and the picture boxes ticked for each provider, the custom server's address and the name of the app Private mode shares, and whether setup was shown. No keys. |
| `bar-spot.json` | Where you dragged the bar to. |
| `mascot-spot.json` | Where you dragged the mascot to. |
| `mascot-spritesheet.png` | Optional [personal mascot artwork](using.md#personal-mascot). The mascot window reads this fixed file locally at startup. Vayun does not upload the file, add it to task history or send it through MCP. |
| `app-notes.json` | The notes you wrote for each app. |
| `history.jsonl` | Your history, described below. |
| `mcp.json` | The port and token for other agents, described below. |
| `live-voice-spend.jsonl` | What Cloud voice cost and when ([Cloud voice](#cloud-voice)). |

- **History** stays on your computer and keeps no screenshots. It is off by default. When enabled, for each finished task it keeps your
  request in full, the mode, how the task ended, the agent's summary, the number of steps, the time and the duration.
  The summary can name what was on your screen. The file is plain text and has no size limit; Settings shows
  the latest 200 tasks. Private mode writes nothing to it. Turning off **Settings → Privacy and safety → Keep history**
  stops new entries and keeps the old ones. **Settings → History → Clear history** deletes the file.
- **The connection file for other agents**, `mcp.json`, exists only after you turn on **Let other agents use
  Vayun (MCP)** in **Settings → MCP connections**. It has the port of the local socket and a token.
  A program that can read the file can start tasks and drive apps through Vayun. On macOS and Linux
  only your user account can read it (mode `0600`). On Windows it has the access rights of your user folder.
  The token is new each time the app starts or you turn the setting on. Turning the
  setting off deletes the file. Quitting leaves it, with a token that no longer works.
  `VAYUN_MCP_FILE` names another place for it. The voice spending ledger follows that folder.
- **Timing logs** are off unless `VAYUN_RUN_LOGS` explicitly names a folder. They can include the model ID,
  timings, token counts, generation IDs, action kinds and text lengths. Old files are pruned on a new run
  after seven days or at 2,000 files. Restrict access to the folder. The task policy disables these logs.
  On Windows without Python they hold the same kinds of things, except token counts and generation IDs: the
  model's name, times, kinds of steps, who paused or resumed the task and the length of a request, a change or typed
  text. They hold no request, typed text, app or window name, picture or error text. Nothing is sent anywhere.
- **Driver journal** recording on macOS and Linux is disabled by patch 0009 even if a directory is supplied. The bridge checks the
  worker cleanup and journal revision markers before connecting. These checks do not authenticate the whole
  driver. Existing logs from other versions remain untouched. Temporary files can still contain observed text.
- **The driver's temporary files** on macOS and Linux: when the window text it has read outgrows its memory limit, the driver writes the
  older part, compressed, to a folder named `computer-use-delivered-…` in the system's temporary folder. It removes
  the folder when its worker exits normally; a worker that is killed can leave it. It also makes small lock files and
  working folders in temporary folders, with names that start with `computer-use-` or `jiuwen-cua-`.
- **The installed app's copy of the driver** is unpacked to `~/.computer-use/runtime` the first time it is needed. On macOS
  it includes **Jiuwen CUA**, the helper that has the Accessibility and Screen Recording permissions. On Windows only
  versions with the C# driver used it, and only when the driver could not run from the app's own folder. It has programs
  and none of your data. It stays after you remove Vayun: delete the folder, and on macOS remove Jiuwen CUA from both
  permission lists.
- **The screen stream's helper** on macOS is copied from the app to `~/Library/Application Support/Vayun/` the first
  time it is needed. It is a program and has none of your data.
- **The local models** are files you download yourself. `~/.cache/vayun/locate` has links to the files of the
  [local model](local-model.md) and the result of checking them, and `~/.cache/vayun/voice` has the speech models
  for Cloud voice. Neither has any of your data.
- **The webview** that draws the windows keeps its own cache. On macOS it is in a folder named after the app in
  `~/Library/WebKit` and in `~/Library/Caches`. Vayun stores nothing of yours in it.
- **Test logs of the Qwen brain** are written only if you set a variable that names a file. `VAYUN_BRAIN_LOG`
  gets counts, timings and errors. `VAYUN_BRAIN_TRACE` gets your request, the model's actions, the text they
  returned and, in a folder beside the file, every picture the model was given. Do not set it on a computer with private content.
- **Running from source** puts the computer-use driver in `~/.vayun/computer-use`. The setup fetches it from GitHub and
  the packages from PyPI, npm and crates.io.
- **What uninstalling leaves** on Windows: Vayun's own files, listed above, in
  `%APPDATA%\com.jirawatp.vayun` (ticking "Delete the application data" in the uninstaller removes them),
  an older version's driver log and `%USERPROFILE%\.computer-use\runtime` if it was used, your keys in Credential Manager,
  the files in `%USERPROFILE%\.cache\vayun`, and the
  local model's files in the Hugging Face cache, which other programs share. The webview's own data
  (`EBWebView`, about 30 MB in `%LOCALAPPDATA%\com.jirawatp.vayun`) goes with the app.
- **Demo recordings** are opt-in developer files. Running the Linux demo with `--record-cassettes`
  sends synthetic tasks to OpenRouter and writes model replies and request fingerprints under
  `qa/demo/cassettes/`. These replies may quote screen text. Review them before sharing.
  Replay uses a local server and does not call a model service.

## Reading the screen on your computer

- **Text recognition on Linux** (`watch_and_click` and `locate`'s check, with the `local-ocr` extra) runs on your
  computer (RapidOCR); the window pictures it reads are not sent anywhere by it. The text it finds is used as the
  driver's own recognition is on macOS and Windows: in the answers the agent's model gets.
- **The screen stream** (the area mode of `watch_and_click`, where its helper is built: macOS, Linux under
  X11, and Windows) keeps the pixels of the one window it clicks in shared memory on your computer while it
  runs. The memory is removed when the stream stops. Nothing of it is sent anywhere. On macOS it needs its own Screen
  Recording [permission](#permissions). On Linux it asks the X
  server for that window's pixels and the app in front, and needs no permission; the .deb installs it beside the
  bridge, in `/usr/lib/Vayun/bridge/screen-stream-linux`. On Windows it is a second process of `vayun.exe` and captures the
  screen at that window's place with Windows.Graphics.Capture, into a named mapping of your login session that
  other users cannot open, and needs no permission; Windows draws a yellow border around the captured screen
  while it runs.

## Other agents, the update check and start at login

- **Other agents through MCP** are off by default. **Settings → MCP connections** lets Codex,
  Claude Code, Cursor and other compatible stdio clients connect through Vayun's MCP server.
  The server talks to the app through a socket on 127.0.0.1. Whatever clients get also goes to their
  own model provider. For any task an agent starts, every connected agent gets the step titles
  (in the native Windows build the kind of step and what the task model or the driving agent calls it),
  any pending question, the reason for a pause and the summary or failure. Step titles and reasons
  are written from what is on your screen, so they can name what is
  there. An agent that drives also gets the screenshots and text its own steps return. Vayun's MCP server
  takes keys and paths out of those titles, questions, reasons, summaries and failures, but only the paths: a
  path in your user folder becomes `~` plus the rest (`~/Documents/Q3 report.pdf` still names the folder and
  file), and any other path keeps its last part (`…/plan.txt`). Your name anywhere else, such as in a window
  title or an email address on screen, goes out as it is. A program that reads the app's token and talks to the
  socket itself gets the full paths. Of a task you
  started yourself, an agent learns only that the task is working, waiting for you, paused or over. No agent gets
  the picture or window text shown with a question, where a guide mark sits on your screen, what voice heard, or
  the keys you use.
  The bridge, which the Windows build without Python does not have, keeps conversation IDs for the 20 most recent
  Drive tasks in memory. If you continue one in Vayun, it becomes a local conversation. When an older ID has expired, a follow-up can include the
  previous request and summary supplied by the overlay, just as it can after a bridge restart.
  Closing a client releases its socket even when the app has no new events to send.
  The MCP server runs in the Rust executable and starts no Python proxy. On macOS, Linux and in the
  compatibility build the desktop app has a separate Python agent and driver. Other clients and the desktop app run separately.
  **Settings → MCP connections → Ask in my MCP client first** is off by default. When you enable it, the client handling
  the request can present a plain-text permission question and return your decision for
  that step. Trust that client to ask you. Its response cannot establish that a person
  answered. The form includes no screen image, code or screen text. Picture reviews and
  Private mode stay in Vayun. The preference uses the existing settings file. The pending
  form lives in memory on the existing connection and adds no service or log.
  For `run_plan`, the MCP proxy reads full accessibility trees for the chosen app and
  checks the targets and expected effects locally. Its result contains step outcomes
  and optional status labels. It omits the tree, typed values and screenshots.
  The next `observe` of that app can return the whole observation to the caller.
  The proxy remembers which app needs a fresh observation and the plan's opaque
  request ID for the current Drive task. Each step still goes through the normal gate.
  [Decision model for MCP plans](#decision-model-for-mcp-plans) is optional, with a built-in
  offline classifier and separately configured local or cloud services. Private mode keeps it off.
  [Drive input checks](mcp.md#moving-clicking-and-typing-with-drive) keep optional request IDs in the
  calling MCP server's memory and salted input fingerprints in the active bridge task. No additional
  file, service or permission is used. The checks inspect text already returned by the driver. A new
  observation after a handoff or uncertain input requests the complete result in the same view,
  which may include more text than a change-only response. The pause reason uses fixed wording
  and may include a wait in seconds. It does not copy the notice into a new log or event.
- **The update check** is off by default. When enabled it sends one GET to
  `https://api.github.com/repos/jirawatp/Vayun/releases/latest` at launch, once a day and when you
  turn the check on. It has the user agent `Vayun-update-check` and nothing else about you. GitHub sees your IP
  address, as any server you connect to does. The system's `curl` sends it and follows `HTTPS_PROXY` by itself, but not
  the proxy set in Windows. Turn it off in Settings → Updates. Vayun installs nothing itself:
  choosing the update opens its `github.com` address in your browser.
- **Start at login** is in Settings → Appearance and is off by default. Turning it on adds a login item for your
  account only, and turning it off removes it. On Windows the item is the value `Vayun` under
  `HKEY_CURRENT_USER\Software\Microsoft\Windows\CurrentVersion\Run`. Where Windows already has the key
  `HKEY_CURRENT_USER\...\Explorer\StartupApproved\Run`, which Task Manager's "Startup apps" reads, turning it on
  also writes a value `Vayun` there that marks the item enabled; that value stays after you turn it off. On
  macOS it is the file `~/Library/LaunchAgents/Vayun.plist`, on Linux the file
  `~/.config/autostart/Vayun.desktop`. Nothing about it is stored in Vayun's own files or sent
  anywhere.

### Decision model for MCP plans

In **Settings → Decision model**, **Use the saved model for MCP plans** starts off.
**Built-in · Offline** runs inside the MCP proxy with bundled examples. It does not contact a
service. Private mode disables the adviser. The main task model and its credentials stay separate.
If the switch is on, choosing another service and clicking **Apply model** changes the destination
for subsequent checks.

For a server model's text checks, the proxy looks for new status, progress, notification and alert labels
in the app's accessibility tree during `run_plan`. It filters editable fields, history, obvious
identifiers and echoes of the plan's typed text. The desktop app checks that the labels occurred
in the most recent plan observation on the owning connection. A request includes the model ID,
fixed classification instructions and up to four labels of 2–80 characters each. No screenshot,
whole accessibility tree, command, clipboard, task description or conversation is attached.
Labels can still contain sensitive words or names. Use the built-in option for confidential tasks.

**Window screenshots require separate permission, off by default.** For each explicit
[`choose` step](mcp.md#letting-a-vision-model-choose-the-next-action), the app can send one
PNG of the named app window to the selected server, together with the model ID, fixed instructions,
a short goal, numbered conditions and action kinds. The caller's executable actions, typed-value
fields, full tree and approval answers are excluded. The image itself is not redacted. It can
include names, documents, notifications, typed text, passwords or other sensitive information.
Goals and conditions can also disclose information. Use this only with trusted callers, apps
and providers. A model request may incur charges before an input permission prompt appears.

Vayun refuses desktop overviews, hidden windows and ambiguous captures. The app binds the image
to the task, observation and requesting connection. It discards an unclaimed image after three
seconds. A second local capture checks that the window is still the same. The app adds no
screenshot archive. The server may keep what it receives according to its own policies.
The app records permission in `decisionVision` in the existing settings file. Changing
provider, address or model in the form resets the image permission for the new choice.
**Turn off screenshots now** revokes it independently of status checks. Turning the main switch
off or entering Private mode suspends sharing and retains the saved permission.

The selected server receives at most one POST per plan step. **OpenAI · Decisions** uses
`https://api.openai.com/v1/decisions` with the selected model ID (default `gpt-6-luna`). Other servers use `/chat/completions`
below the selected base address. There are no automatic redirects, retries or fallback to a different API.

- **Ollama** uses `http://localhost:11434/v1` and **LM Studio** uses `http://localhost:1234/v1`.
  A custom HTTP server must use localhost, 127.0.0.1 or [::1]. HTTP calls have no authorization
  header. A local server may itself forward data depending on how you configured it.
- **OpenAI** uses `https://api.openai.com/v1`, **Google** uses
  `https://generativelanguage.googleapis.com/v1beta/openai`, **DeepSeek** uses
  `https://api.deepseek.com`, **OpenRouter** uses `https://openrouter.ai/api/v1`,
  and **Custom server** uses the HTTPS base URL you confirm. The service receives its own
  bearer key, can see your IP address and may charge for requests. Consult its data policy.

OpenAI Decisions receives a single choice question and the filtered labels or window evidence
described above. Vayun disables prompt caching by requesting explicit mode without breakpoints
as described in the [Decisions guide](https://developers.openai.com/api/docs/guides/decisions).
OpenAI Chat Completions uses `store: false` for text and images. Provider retention policies still apply.

**Test API key** is a separate, manual check in **Settings → Decision model**. Even in Private mode, pressing the button
sends the entered key, or the saved key if the field is empty, as a bearer credential to the HTTPS
destination displayed next to the button. The provider sees your IP address. No task text, labels,
clipboard data or screenshots are included. Vayun discards the response after checking the result.

- **OpenAI · Decisions** makes one potentially billable model call. It sends the editable Model ID,
  a fixed JSON object containing the color blue and one question asking the model to choose
  blue or red. The request uses [POST /v1/decisions](https://developers.openai.com/api/reference/resources/decisions/methods/create)
  with prompt caching disabled. It never falls back to a model list or retries.
- **Other HTTPS options** use GET `/models` under the selected base URL
  ([OpenAI model list](https://developers.openai.com/api/reference/resources/models/methods/list))
  or [GET `/key` on OpenRouter](https://openrouter.ai/docs/api/reference/limits). These checks do not run a model.

The test neither saves the key nor enables sharing. Both OpenAI options use the same decision key.
Replacing it changes the credential used by both options.

The existing settings file stores the switch, provider, model ID and optional custom base URL.
Keep credentials out of model IDs and URLs. Decision keys are saved separately by provider
and destination in the system keychain under `com.jirawatp.vayun` with the prefix `VAYUN_DM_`.
Changing providers leaves the saved key in place for that destination. To replace it, paste a
new one and apply. Remove stored credentials using your operating system's credential manager.
The MCP proxy and the main task model do not receive the decision key. There is no new activity
log or history file. The caller receives a fixed status, an option number or a failure indication, never raw model
output. Disabling the switch drops late replies. A request already sent cannot be withdrawn.

## Voice

- **Voice** on macOS is turned into text by the system speech recogniser on your Mac only. If your language
  cannot be recognised on the Mac, voice is off and nothing is sent. On Windows it uses the webview's speech
  recognition, which may send your audio to Microsoft; type instead to keep it local. On Linux, voice works
  only where WebKitGTK has speech recognition.

## Cloud voice

- **Cloud voice** is off at first launch. Saving a key or selecting a provider does not grant microphone
  access or start a session. Turn the voice on explicitly. Picture sharing and approval by voice are separate
  choices. Closing the overlay or choosing Private mode stops the session.
- **A voice you left on** (Gemini, GPT Realtime, OpenRouter or Qwen) starts when you open the bar, also after a restart of the app, with
  the pictures you ticked for it. It is on while you have not clicked **Turn off** since you turned it on.
  **Turn off** keeps a voice off, also after a restart, until you turn it on or pick another voice. Private mode forgets
  that a voice was left on and which pictures were ticked. No voice starts with the bar in Demo, in Private mode, on
  Linux, or with **Settings → Appearance → Microphone on when the bar opens** off (or the mic turned off in the panel); dictation is used where it can be.
  Dictation also takes over when the voice has not connected within 10 seconds of opening, or ends by itself.
- **GPT-Live-1.2 preview** (macOS, `scripts/start.sh --gpt-live`). The bridge uses `OPENAI_API_KEY` to open a
  session at `https://api.openai.com/v1/live/sessions`. WebRTC negotiation includes local network candidates.
  Once connected, OpenAI receives continuous microphone audio, including silence, background speech and short
  commands. With picture sharing enabled, OpenAI also receives up to one frame per second from the task's
  latest window picture or a fresh whole-screen capture when idle. Each scope has its own switch, off by default.
  The local Silero detector cuts playback and pauses a running task when you speak. Resume it manually.
  The launch script fetches optional packages from PyPI, including Silero weights in `build/silero/` if missing.
  The model has no desktop tools. The bridge reserves $0.05 for audio or $0.07 with video in the same hourly
  ledger described below, even if you stop early. The preview ends after 60 seconds including connection time.
  See [setup and the optional synthetic test](live-voice.md#gpt-live-12-preview).
- **Gemini, Qwen, GPT Realtime and OpenRouter** require both local models described below, so when you start speaking is never
  told by loudness alone, and a short holding word (停, 等一下, wait, pause…) is acted on here and not sent, also on a
  slow connection or when the local recognizer fails. Said while the task is already paused by you, it is sent like any
  sentence, because it may mean the end of the task. Other short commands (继续, 取消, continue, cancel) go to the
  model like any sentence, with the hands held. While it is on, the panel and the pill say so in orange with what it
  has cost. Closing the overlay turns it off. On macOS this uses microphone permission; on Windows it
  needs "Let desktop apps access your microphone" on in Settings → Privacy & security → Microphone. Local dictation
  stops during Cloud voice. On macOS an AVAudioEngine with voice processing enabled records and plays replies
  together; on Windows the system's Voice Capture DSP records with echo cancellation while WASAPI plays replies.
  Speech detected locally cuts off playback and holds the task. By default this voice stream sends no desktop
  pictures; the two picture switches below are off until you tick them.
  A desktop task still uses its own configured model and sharing rules.
  - *Where:* Qwen sends speech to the selected Alibaba Cloud workspace at
    `{workspace}.{region}.maas.aliyuncs.com` over WebSocket with `DASHSCOPE_API_KEY` in the Authorization header.
    Set `DASHSCOPE_WORKSPACE_ID` and `DASHSCOPE_REGION` (`cn-beijing` or `ap-southeast-1`) in the launch environment.
    The model is `qwen3.8-omni-flash-realtime`. DashScope transcribes speech and receives tool results.
    If you speak over a Qwen reply, Vayun asks DashScope to cancel that reply as soon as speech is
    detected. This signals the interruption even for a local pause. The pause words and audio stay on your computer.
    Qwen receives the task state (idle or running) with each reply request. With `voice_screen` on (below), while a
    task runs, it also gets before a sentence a status line with the task's step count and the title of its last
    step (written by the task's model from what is on your screen, so it can name what is there). Prior session summaries stay local for Qwen. [Limits and pricing](qwen-omni-live.md).
    With **Settings → Privacy and safety → Approve confirmations by voice** on (off by default), while a question is on screen
    Qwen is also told that one is open, and may answer it with its one tool, `intent` (kind answer, allow or deny,
    with your words quoted); with `voice_screen` on it also gets the question's words (written from what is on your
    screen) as a status line before a sentence. The answer counts only if the quoted words are the whole of what you
    said and not a question (a part, such as "可以" out of "不可以", or a question, such as "可以吗？", answers
    nothing), for the question open when you began; it then answers that question through the overlay, as its
    buttons do. Nothing is stored. A conflicting local transcript blocks approval. A mishearing that the transcript
    shares is not guarded against: a misheard "可以" allows the step.
  - *Where:* By default, Google's Gemini Live API, over one WebSocket to `generativelanguage.googleapis.com`, with your
    `GEMINI_API_KEY` in the request header only. It is billed to that key. Only `gemini-4-live`, whose prices the
    bridge knows, is used. Gemini gets what Qwen gets: the task state (idle, running, paused, a question on screen)
    with the rules and tools for it (`contextUpdate`, sent again before a sentence when it changed), with
    `voice_screen` on the same progress line, with Approve confirmations by voice on the question's words and the
    answer kind of `intent`, and the pictures below. The connection stays open while Cloud voice is on: with nothing said, the
    bridge tells it every 60 s that it is still wanted (the rules again; no audio, nothing the model answers), since
    Google closes one idle for 120 s, and replaces it after 50 minutes.
  - *What Gemini says aloud:* while the panel's speaker button is on (its default), Google also gets the text of what
    Gemini is to say: a finished task's result, and the question of a step that needs your OK, also with Approve
    confirmations by voice off. Up to 600 characters each. They can name what is in your apps. Muted, neither is sent.
  - *Where:* GPT Realtime (`voice_provider` `openai`), OpenAI's Realtime API, over one WebSocket to `api.openai.com`
    (`/v1/realtime`), with your `OPENAI_API_KEY` in the Authorization header only, billed to that key. The model is
    `gpt-realtime-2.1` (GPT-Live-1.2 itself is offered only on the preview's WebRTC session API); OpenAI transcribes
    each sentence with `gpt-4o-mini-transcribe` and receives the answers to the model's own calls. Your voice goes as
    24 kHz audio (the 16 kHz sentence, upsampled on your computer). GPT Realtime gets what Gemini gets: the task state with the
    rules and tools for it (`session.update`, before a sentence when it changed), with `voice_screen` on the progress
    line, with Approve confirmations by voice on the question's words and the answer kind of `intent`, the pictures below, and
    when a connection opens again the text of what you said earlier (the same as Gemini's). If you speak over a
    reply, Vayun asks OpenAI to cancel it. The connection stays open while Cloud voice is on: with nothing said,
    Vayun sends the current rules again every 120 s (no audio, nothing the model answers) and replaces the
    connection after 50 minutes (OpenAI ends one at 60).
  - *Where:* OpenRouter (`voice_provider` `openrouter`), over one WebSocket to `openrouter.ai` (`/api/alpha/realtime`)
    with your `OPENROUTER_API_KEY` in the Authorization header only, billed to that key. OpenRouter passes everything on
    to OpenAI, the only provider Vayun lets it use, and gets what GPT Realtime gets. Each sentence goes there twice:
    in the session, and as a 16 kHz WAV file to `https://openrouter.ai/api/v1/audio/transcriptions`, because OpenRouter
    does not transcribe inside a session. OpenRouter's Realtime guide does not say how long it keeps a session's audio.
    The connection stays open as GPT Realtime's does and is replaced after 25 minutes (OpenRouter ends one at 30).
  - *What:* your voice as 16 kHz mono audio for each sentence that is not a holding word: from 300 ms before your
    computer hears you start (so the first syllable is whole) to about 500 ms after you stop (the quiet that ends the
    sentence), and nothing between sentences. Short status lines (a task is running, paused) and the answers to the model's own calls.
    When a connection opens again, the task's state and the text of what you said earlier while it was on (made on
    your computer; the server keeps no session; forgotten when the task ends or Cloud voice goes off). Holding words
    ("停一下", "暂停", "wait") are recognised on your computer and are not sent, unless you had already paused the task; "继续" and "cancel" are sent. When you start
    speaking is told on your computer by the Silero VAD model (`silero_vad.onnx`), and short commands by a local speech
    model, both read from `~/.cache/vayun/voice/` (or `VAYUN_VAD_MODEL`, `VAYUN_VOICE_MODEL`); the
    app downloads them only when you click **Download** (see [Model providers](#model-providers)).
  - *Pictures with a sentence while a task runs* (`voice_screen` on `set_live_voice`, Qwen, Gemini, GPT Realtime and OpenRouter, off unless the
    overlay sends it): with each sentence that goes to the model, at most one picture: the newest picture the task's
    own model was given (a window the task may see, or a part of one), scaled down to fit 640x360 and sent as a JPEG
    (about 8-40 KB). No new capture is made; with a local task model, this is the first time that picture leaves
    your computer. Not while the task is paused, never in Private mode or while one app is shared, never for a
    holding word kept on your computer, and nothing between sentences.
  - *Pictures with a sentence while no task runs* (`voice_screen_idle`, a switch of its own, Qwen, Gemini, GPT Realtime and OpenRouter, off unless
    the overlay sends it): when you speak with no task running, one read of the whole screen, made when your
    computer hears you start (on macOS through the computer-use driver; on Windows the app itself copies the main
    display once), scaled down to fit 960x540 and sent as a JPEG (about 15-40 KB) with that
    sentence only. It
    shows whatever is on your screen, other apps included. Never in Private mode or while one app is shared (Cloud
    voice cannot be on then), never for a holding word, nothing between sentences, nothing while the microphone is
    off. Only the overlay's own switch line carries either switch; no remote action, MCP tool or voice intent can
    turn them on, and Vayun forgets both when Cloud voice goes off. With the GPT-Live-1.2 preview they work as its preview describes. In the panel they are two
    boxes under **Voice**, above the cloud voice switch, shown when every app is shared (cleared in Private mode),
    each with a line saying what goes; they are read when cloud voice starts and cannot be
    changed while it is on. What you tick is kept for each provider in `settings.json` and used each time that
    provider starts, until you untick it or choose Private mode. The GPT-Live-1.2 preview starts unticked each time.
  - *When:* the microphone stays on while Cloud voice is enabled, including during replies. Audio leaves
    the computer only for detected speech after local command checks. The
    connection stays open while Cloud voice is on (Gemini, Qwen, GPT Realtime and OpenRouter, above) and carries nothing between sentences.
  - *Cost cap:* $5.00 in any rolling hour. Vayun checks before sending more and turns off at the limit.
    Billing arrives after each reply, so the final reply can exceed the remaining budget. A reply whose
    cost the server does not report is counted as $0.05, several times what one costs. What it spent is kept on
    your computer, amounts and times only, in `live-voice-spend.jsonl` in Vayun's application data
    (`~/Library/Application Support/com.jirawatp.vayun/` on macOS), so a restart does not reset it.
  - If enabled, timing logs record that a sentence was heard and what was done, with text lengths and how loud it was,
    never your words. The Windows build without Python writes nothing about a sentence.
