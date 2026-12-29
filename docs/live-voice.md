[← Vayun](../README.md) · [All guides](README.md)

# Cloud voice on macOS and Windows

## Try full-duplex voice (experimental)

> **Preview.** Cloud voice and voice approval both start off. Adding a key does not turn either on.
> A voice you explicitly left on can [start again](privacy.md#cloud-voice) when the bar opens.

With Cloud voice on, you talk to the agent while it works. You can change the task, queue the next one, pause
it, or answer its questions, without the mouse. This section repeats the test we ran on macOS. It works the same
on Windows.

**You need**

- **A key for the ear**, the cloud model that hears you. Choose one:
  - **Gemini** (what we tested): `GEMINI_API_KEY`.
  - **GPT Realtime**: `OPENAI_API_KEY`.
  - **OpenRouter** (the same GPT Realtime model, not tested with a real key yet): `OPENROUTER_API_KEY`, the key the
    default desktop task model uses.
  - **Qwen**: `DASHSCOPE_API_KEY`, `DASHSCOPE_REGION` and `DASHSCOPE_WORKSPACE_ID`.
- **A key for the desktop task model**, the model that does the work: `OPENROUTER_API_KEY`.
- **The two local speech models**: see [Cloud voice: the two local speech models](#cloud-voice-the-two-local-speech-models).
- **Microphone access.** macOS asks the first time you turn Cloud voice on. On Windows, turn on *Let desktop apps
  access your microphone* in Settings → Privacy & security → Microphone.

**Start**

1. Install the app ([Download](../README.md#download)), or run from source ([Run from source](install.md#run-from-source)).
   - From source, add the voice packages once. A Windows build without Python needs none:
     `uv pip install --python bridge/.venv/bin/python -e "bridge[live,local-words]"`.
2. Give the app the ear's key. For **Gemini**, **GPT Realtime** and **OpenRouter**, pick the ear under **Voice** in the panel, then
   click **Use this key** if it was found in your shell or keychain, or paste it and click **Save key**. For **Qwen**,
   set its three variables in your shell profile and click **Use this key**. You can also start the app with the key in
   its environment, and then click **Use this key**:
   - On macOS, an app opened from the Dock doesn't see your shell variables, so start it with
     `open -n /Applications/Vayun.app --env GEMINI_API_KEY="$GEMINI_API_KEY"`.
   - For another ear, pass its variables the same way (`--env` once per variable).
   - From source, export the key before `scripts/start.sh`.
   - On Windows, set `GEMINI_API_KEY` as a user environment variable, then start Vayun.
3. Set the desktop task model in **Settings → Models**:
   - pick **OpenRouter** and enter `qwen/qwen4-35b-a3b` (Qwen qwen4-35b-a3b, what we tested) or `anthropic/claude-haiku-5.5`;
   - paste the OpenRouter key in **API key** and choose **Save**;
   - leave **How tasks run** on **Cloud model** (**Your model** for a local or custom server).
4. Turn **Settings → Privacy and safety → Approve confirmations by voice** on only if you need it (off by default).
   Say “confirm”, “yes” or “确认” to approve a step, or “no” or “不要” to decline. “Okay” and “好的” leave
   the card open. A question with a picture or a longer text must be read in the panel first. In a shared space,
   turn voice approvals off to require a click. Voice cannot identify speakers.
5. Open the panel (⌥Space, or Alt+Space on Windows) and choose **Act** (⌘1 / Ctrl+1).
6. Click **Voice** and choose the ear in the list (**Gemini**, **GPT Realtime**, **OpenRouter** or **Qwen**). Beside it are two
   optional boxes, both off by default:
   - **Show the task's window**: while a task runs, each sentence you say goes to the ear with one small picture of
     the task's window, so you can ask about what it is doing.
   - **Show my screen when no task runs**: while no task runs, each sentence goes with one picture of your whole
     screen (on Windows, of the main display), so you can ask about what you see.

   The pictures go to the ear's provider. With neither box ticked, the ear hears you but sees nothing; Cloud voice
   works either way.
7. Click **Turn on cloud voice** (Gemini, once set up, turns on by itself the next time you open the bar, with the boxes you ticked). Allow the microphone if asked, and wait a second while the local models load. While a
   model or the key is missing, the panel lists it with a button that gets it, and this button stays off.
8. Say a task, then talk while it works: change it, pause it ("停", "wait"), go on ("继续"), or stop it ("取消").
   A stop always pauses first; to end the task, say so again while it is paused, or use the panel's button. When
   the task asks before a step, answer the card aloud ("好", "批准粘贴", "可以", "跳过").
   [From nothing to talking over a task](#from-nothing-to-talking-over-a-task) explains each.

**Known limits of this preview**

- A sentence is decided when it ends, after about half a second of quiet.
- The cloud model sometimes misses a call. The task then stays paused; say it again.
- Single short words like a lone "停" are sometimes not recognized; the task then stays held.
- Other people talking nearby hold the task like you do.
- Spending is capped at $5 in any rolling hour.
- A lost connection opens again by itself, with waits of up to 30 seconds, until you turn Cloud voice off. A task
  that you hold meanwhile stays held.
- More in [Known limits](#known-limits).

**If something fails**

- The switch says what is missing.
- Timing logs are off unless `VAYUN_RUN_LOGS` names a folder. In the native Windows build they cover tasks, not the
  voice connection. The patched driver disables its session journal.
- See also [Check your setup](setup-check.md).

## Cloud voice: the two local speech models

Cloud voice needs two small speech models on your computer, and without them it does not turn on. Click
**Download** under **Voice** in the panel, or on the voice page of the setup window: the app fetches what is missing
(about 135 MB) from the sherpa-onnx releases on GitHub, checks each file's SHA-256 and keeps it in
`~/.cache/vayun/voice`. Nothing is downloaded before you click. Both are open weights:

| Model | What it does | Size | Licence |
|---|---|---|---|
| X-ASR 160 ms streaming recognizer, Chinese and English (sherpa-onnx) | Hears short commands such as "stop" or "停" on your computer, so they act at once | 134 MB | Apache-2.0 |
| Silero VAD | Detects when you start and stop speaking | under 1 MB | MIT |

To fetch them by hand:

```bash
mkdir -p ~/.cache/vayun/voice && cd ~/.cache/vayun/voice
curl -LO https://github.com/k2-fsa/sherpa-onnx/releases/download/asr-models/sherpa-onnx-x-asr-160ms-streaming-zipformer-transducer-zh-en-int8-2026-06-05.tar.bz2
tar xjf sherpa-onnx-x-asr-160ms-streaming-zipformer-transducer-zh-en-int8-2026-06-05.tar.bz2 && rm sherpa-onnx-x-asr-160ms-streaming-zipformer-transducer-zh-en-int8-2026-06-05.tar.bz2
curl -L -o silero_vad.onnx https://github.com/k2-fsa/sherpa-onnx/releases/download/asr-models/silero_vad.onnx
```

To keep them elsewhere, point `VAYUN_VOICE_MODEL` at the extracted X-ASR folder and `VAYUN_VAD_MODEL`
at `silero_vad.onnx`; the app then downloads nothing there. Cloud voice also needs the key of the voice provider you
choose, for example `GEMINI_API_KEY` for Gemini; see [Setup](#setup).

## The rule voice follows

Every change to cloud voice is checked against this rule.

- **Confirming a number** requires an unambiguous answer. For example,
  “yes ไม่” contains a Thai refusal and cannot confirm a readback.
  The same applies to a question containing `?`, `¿` or `؟`. If Vayun cannot
  prepare the readback it asks for a new request and keeps the task paused.
  A later “yes” cannot submit the failed request.
- **One table decides what a sentence does** ([Rust in the Windows package](../native/speech/src/policy.rs),
  `voice_decide.decide` in `bridge/openskydive_bridge/voice_decide.py` in the checkout,
  RFC v2, the user's decision of 2026-12-21). The ear (the cloud voice model) has one tool, `intent`: what kind of
  thing you said (request, change, answer, stop, pause, resume, cancel_queued, question, chat, ack, unclear) and
  your own words it rests on (`evidence`), which must be found in the transcript. The kind routes; what runs is
  always your words, never the model's text. Schema and examples: `protocol/voice_intent_tool.json`.
- **One word table, for a hard pause only.** 停, 等一下, 暂停, stop, wait, hold on, pause, in a sentence of at most four
  syllables ("停一下", "请暂停"), pause the task the moment this machine's recognizer hears them, before any model does.
  They never end a task and never go on. In a task that is already paused there is nothing to hold, so these words go to
  the ear like any sentence: "stop" said then ends the task. No other word list reads what you mean.
- **A stop is a pause.** "取消", "不做了", "stop the task": the ear's stop pauses the task, as the hard pause does. The
  task ends only on an exit said while it is paused (the ear's stop, your words quoted), or the overlay's button.
- **Going on and answering a card are the ear's.** "继续" (or "好了，没问题了，你继续做吧") goes on only by the ear's resume
  with your words quoted, and only from a pause voice made. With Approve confirmations by voice on, "批准粘贴", "同意粘贴",
  "嗯，可以" answer the card yes and "跳过" no: the ear's answer, quoting your whole sentence, which is not a question. A
  part of it is no answer ("可以" quoted out of "不可以"), nor is a question ("可以吗？"), for the card that was open
  when you began. This machine's words alone do neither. When no cloud transcript comes, going on (never an answer) needs
  this machine to have heard the same whole sentence that the ear quotes.
- **What you say while a task runs:** a change goes to the task; a new request is queued: the panel shows it
  ("Next: …"), and it starts by itself, as a typed task in your words, when the current task ends with its answer.
  The ear's cancel_queued ("那个不要了", "算了", "never mind") and the cancel button beside it drop it; a failure drops it
  too. A pause or a stop keeps it.
- **Anything else unclear takes one default.** A sentence the ear made no call for, one whose quoted words you did not
  say, a question, chat: a running task stays paused and the bar says so ("没听清，任务已暂停，请再说一遍"). Only the ear's
  ack ("嗯", "好的") or the ear's word of no speech lets it go on. A vague change ("点它", the ear's `needs_which`) is
  asked about. A pause your mouse or keyboard made goes on by the ear's resume with your words, as a spoken pause does
  (the user's decision, 2026-12-21: no wait after the touch; touch again to pause again). The pause button or a
  question on screen is never let go by voice. Clicks
  still ask first.
- **The rest of a request joins it.** A sentence begun within 1.5 s of the end of a request the ear heard cut off
  (`complete: false`), while that request waits, is starting or has just begun, goes with it as one request in your
  words.
- **On macOS, a spoken request in Act mode may open the app it names before the agent's first model call.** The ear's
  `intent` for a request can also name an app to open and say whether opening it is the whole request. The bridge
  opens it only when your words name that app by its whole name, it is closed, it is known by its system identity,
  and no window app runs without one; then it opens and reads it through the same checks as the agent's own calls
  (asking first, pause and stop, Private mode, which refuses any app but the shared one). "Open Calculator" alone then
  ends with "Opened Calculator." and no model call; a follow-up is told what was done. With no app named, a name two
  apps share, or an app already running, the task goes to the agent as before. A task that started on your first
  words (early start) opens nothing this way. The classic agent and the live brains never open, and on Windows and
  Linux the ear is not asked for an app. Set `VAYUN_OPEN_FIRST=0` where the bridge starts to turn it off.

## GPT-Live-1.2 preview

This optional mode is for conversation and questions about your screen. The desktop agent keeps its own
model and permissions. You can interrupt a spoken answer. Speaking while a task runs pauses it locally.
Use **Resume** to continue the task.

1. Use a development checkout on macOS. Provide `OPENAI_API_KEY` in the launch environment or the
   Vayun Keychain entry for OpenAI. Keep it out of the webview and command arguments.
2. The preview uses the Silero speech detector at `~/.cache/vayun/voice/silero_vad.onnx` or
   `VAYUN_VAD_MODEL`. If neither is configured, the launcher downloads the `silero-vad` wheel to
   `build/silero/` for its ONNX weights. This mode does not need the local command recognizer.
3. Run `scripts/start.sh --gpt-live`. It installs the optional `bridge[gpt-live]` dependencies and enables
   the OpenAI key lookup even if the desktop agent uses a different provider. The mic stays off.
4. Open the panel before starting any task. Click **Voice**, choose **GPT-Live-1.2** and consent to continuous
   microphone streaming. To ask about the screen while idle, also select **Show my screen when no task runs**.
   The task-window option is independent. Click **Turn on cloud voice** and wait until the connection is ready.
5. Try asking it to count slowly. Change the picture, interrupt it and ask what it sees now. Click
   **Turn off** to end the session. Reopening requires fresh consent.

The bridge exchanges SDP over HTTPS with OpenAI and sends 20 ms microphone blocks over WebRTC, including
pauses and short commands. Incoming audio continues to drain when local speech cuts playback. Video uses at
most one frame per second. During a task, only the latest available task picture is eligible. Idle sharing
captures the entire display. No screen data is sent in Private mode. Voice cannot start, change or authorize
desktop actions in this mode. The session ends after 60 seconds. The local reservation covers a full minute
even if you stop earlier. See [OpenAI's session pricing](https://developers.openai.com/api/docs/models/gpt-live-1.2).

For a local test, run `bridge/.venv/bin/python qa/replay/gpt_live_loopback.py`. It runs the overlay protocol
through the Python session using two local peers, tones, an energy detector and changing colours. To test
the provider separately, `bridge/.venv/bin/python qa/replay/gpt_live_probe.py --live` opens one **billable**
session with an environment key. This sends synthetic English speech and two solid colours. It creates
temporary local audio files for speech synthesis and deletes them after decoding. Neither check records
the screen or microphone. A gap in received audio alone cannot establish that the model followed a new instruction.

### Interrupting an answer

With the local X-ASR model (see [Setup](#setup)), all three providers can keep playing through a
short “嗯嗯” or “mm-hmm”. The app lowers the volume of incoming speech while checking the words.
A correction, a pause request or an uncertain result cuts the reply. Speech still holds desktop
actions immediately. Acknowledgements never resume them. The filter cannot identify who is speaking.

When speech pauses a desktop task, the app requests a driver reset for a running tool call
without waiting for a transcript. It skips pending clicks and keystrokes that an external agent
queued before the interruption. Input already delivered to the operating system cannot be undone.
Check the screen before resuming the task.

Gemini and Qwen keep short acknowledgements local when recognized before audio handoff.
In the GPT-Live preview the microphone continues streaming and the provider may still
interrupt its answer. Without X-ASR the preview
cuts playback immediately on speech detection.

The app only adjusts incoming audio. Already scheduled speech may still be audible. Slow or
incorrect recognition can cut a reply by mistake. To enable the local check for GPT-Live, set
`VAYUN_VOICE_MODEL` to the extracted X-ASR directory before running `scripts/start.sh --gpt-live`.

When interrupted, the app clears queued audio. It normally waits for 300 ms of silence before
playing GPT-Live audio again. Gemini and Qwen normally wait for 500 ms before ending a turn.
If the partial transcript ends in an unfinished phrase such as “我想查” or “change it to”, the app
waits for up to 800 ms of silence. This uses a small set of Chinese and English phrases. Without
X-ASR, GPT-Live can still use incoming transcript fragments to extend the wait.

Try saying “我想查”, pausing briefly, then adding “上个月的明细”. The GPT-Live microphone stays
live throughout the pause. The app drops any buffered reply if you keep speaking. The preview also
requests [low speech eagerness](https://developers.openai.com/api/docs/guides/live-conversations).

WebRTC gives the app a single audio track. If the interrupted voice continues, the app discards it until
it detects a 120 ms quiet interval or a gap in media timestamps. It can hold the beginning of a new reply
in memory during the local pause. A gap is an estimate. A long pause in the previous answer or two
answers without a gap can still confuse playback.

## Gemini, Qwen, GPT Realtime and OpenRouter

### From nothing to talking over a task

1. **Get the two local speech models.** Follow [Cloud voice: the two local speech models](#cloud-voice-the-two-local-speech-models).
   Without them, Cloud voice does not turn on.
2. **Give the app the key of the ear you will use.** Pick the ear under **Voice** in the panel. For Gemini,
   GPT Realtime and OpenRouter, paste the key there and click **Save key**. If the app finds a key in your environment,
   login shell or keychain, click **Use this key**. When your desktop task model uses the same provider (Gemini, OpenAI
   or OpenRouter), its key from **Settings → Models** works without that click.

   | Ear (the panel's list) | What it needs |
   |---|---|
   | **Gemini** (the default) | `GEMINI_API_KEY` ([Google AI Studio](https://aistudio.google.com/apikey)) |
   | **GPT Realtime** | `OPENAI_API_KEY` |
   | **OpenRouter** | `OPENROUTER_API_KEY` ([OpenRouter](https://openrouter.ai/keys)) |
   | **Qwen · voice** | `DASHSCOPE_API_KEY`, `DASHSCOPE_REGION` and `DASHSCOPE_WORKSPACE_ID` (Alibaba Cloud Model Studio) |

   On macOS, an app opened from the Dock or Finder does not see variables you set in a terminal. Start it with them,
   for example `open -n /Applications/Vayun.app --env GEMINI_API_KEY="$GEMINI_API_KEY"`. From source,
   export the variable before `scripts/start.sh`. On Windows, set it as a user environment variable and start the
   app again.
3. **Choose the desktop task model** in **Settings → Models**, as in the [quick start](../README.md#run-your-first-desktop-task).
   It is separate from the ear: the ear hears you, and the desktop task model does the work. Under
   **How tasks run**, **Cloud model** (the default; **Your model** for a local or custom server) uses the model you
   entered. **Streaming** (experimental) lets Gemini Live act. It may get steps wrong, or say that a step is done when
   it is not. It needs a Gemini API key and is not available on Linux yet. On macOS, with **Gemini** as the ear, one
   session hears you and acts, which is faster. On Windows, setup offers it too, but voice and tasks have a session
   each, and each step of a task opens a new one. Whether that is faster than a cloud model has not been measured.
   **Qwen Omni (realtime)**, under **Another realtime model**, needs the DashScope variables above. A change applies
   from the next task, and turns Cloud voice off: turn it on again in the panel, or close and open the bar.
4. **Choose the mode** in the panel: **Act** (⌘1 / Ctrl+1) or **Background** (⌘2 / Ctrl+2). In Act, the app a task
   works in comes to the front, and touching the mouse or keyboard pauses the task: say "继续" or press ⌘P. In Background, the app stays
   where it is and your mouse and keyboard don't pause it, except during a step that takes them over (asked
   first). See [Modes](using.md#modes) and
   [Shortcuts](using.md#shortcuts).
5. **Turn Cloud voice on.** Open the panel (⌥Space on macOS, Alt+Space on Windows, Ctrl+Shift+Space on Linux) before you start a task.
   Click **Voice**, pick the ear in the list, click **Turn on cloud voice**, allow microphone access the first time,
   and wait about a second while the local models load. If something is missing (a model or the key), the panel
   says what and cloud voice stays off.
6. **Talk.** Say a task: "打开计算器，算十二乘七". While it runs, talk over it:
   - "停一下" or "wait" pauses at once; "继续" or "go on" resumes.
   - "改成八乘七" or "make it 8 times 7" changes the task before its next step.
   - A new request waits and starts when this task ends.
   - "取消" or "stop the task" pauses it too. To end it, say so again while it is paused ("不做了", "end the
     task"), or press the panel's stop button.
   - With a confirmation card on screen, answer it in your own words: "批准粘贴", "可以" or "yes" allows the step,
     and "跳过" or "no" skips it. The words must be what you said; the card stays open otherwise.
     Turn this off in **Settings → Privacy and safety → Approve confirmations by voice**.
   The bar says what voice does: **Listening**, **Hearing you** (green, with your words as they are heard), **Heard you**
   or **Speaking**. While voice has the task paused, it says whether "continue" works or the change must be repeated.
   Stopping the task also turns Cloud voice off, and the bar says so.
7. **If a change did not get through**, the task stays paused, and the bar says **没听清，任务已暂停，请再说一遍**
   (in English: *Didn't catch that: paused. Repeat the instruction or press Resume.*). Saying "继续" or "continue"
   alone cannot restart it, and neither can a sentence begun while an earlier one was still undecided.
   - Repeat the change. Once the agent accepts it, say "继续" or "continue".
   - To go on with the current plan, press **Resume** (⌘P / Ctrl+P).
   - Say "不做了" (the task is paused, so this ends it), or press **Esc Esc**, to stop the task.
   A short "嗯" or a cough never pauses it. If this computer heard more than the cloud transcript has ("不要继续"
   heard as "继续"), the task stays paused too.
8. **Turn it off** with **Turn off** beside the cloud voice line, or close the panel: Cloud voice never listens while the panel is closed.
   A voice you left on starts again when you open the panel, also after a restart of the app, with the picture boxes you
   ticked for it. **Turn off** keeps it off until you turn it on or pick another voice. Private mode turns it off and
   clears the boxes. Another agent's request never starts it.

### How it works

Open the panel before starting a task, click **Voice**, pick an ear, click **Turn on cloud voice**, allow microphone access and wait for the local
models to load. Speak a task, then speak over a reply to change it. For example, say “Read the first row of
the spreadsheet” and then “Change it to the second row.” Check the panel for whether the change was taken.
Click **Turn off** or close the overlay to stop listening. Private mode disables it.

On macOS the same AVAudioEngine captures and plays speech with system echo cancellation enabled. Windows uses
[its own echo cancellation](#known-limits). Local dictation
gives up the microphone while this switch is on. The native process sends 20 ms frames of 16 kHz mono PCM
to the bridge. In the Windows build without Python, a [worker in the app](../src-tauri/src/native_voice/cloud.rs) does the
bridge's part. It plays 24 kHz mono replies and discards queued audio on interruption. Audio stays out of
webviews, MCP and history. The live voice stream has no capture of its own and no stream of the screen. Two
switches on `set_live_voice`, both off unless the overlay sends them, let one small picture (JPEG, fit to 640x360 for the
task's, 960x540 for the whole screen) go with a sentence the model hears: `voice_screen` while a task runs (the newest screenshot of the task's window
its own model was given; no new capture) and `voice_screen_idle` while none runs (one driver read of the screen at
speech onset; the Windows build without Python copies the main display itself). Why one picture a sentence and not a stream: the measurements in `qa/screen_probe/`. The
desktop agent still uses its own model and sharing settings.

### Setup

- Both local models below (Silero VAD and the command model, from source with the `local-words` extra). Without either, the
  switch says which is missing and stays off, so speech onset is never loudness alone and a short command is never
  sent to the cloud. (The test harness may run without them; the app's bridge may not.)
- The ear's key in the bridge's environment (see the table above): `GEMINI_API_KEY` for Gemini. Without it the switch says cloud voice is not set up.
  The Windows build without Python reads the key itself and passes it to no other process.
  The key is read only when a connection opens, goes only into the request header, and is scrubbed from
  everything the bridge sends or logs.
- From source, the `live` extra: `pip install -e "bridge[live]"` (`websockets`).
- Gemini speaks when you ask it a question and no task runs, when it asks you something back (which one you meant, or, with one session for the voice and the actions on macOS, whether it heard a number right), when a step needs
  your OK, and when a task ends with a result. GPT Realtime speaks only to answer a question and to ask which one you meant. To
  small talk, and next to their calls, they say nothing you hear; the run log keeps only how long that was. The answer
  comes from what the model knows: it does not look at your screen, and it can start nothing. Whether you asked it or somebody else in
  the room is the model's judgement. A question said while a task runs pauses the task, as before, and is not answered.
- **The speaker button** by the panel's status mutes spoken replies at once, also during a reply. Cloud voice still hears you.
  Everything it would say is on screen, except the answer to a question, which is not asked for while muted. With one session for the voice and the actions, a number that was heard only once is then shown as "Heard: 1500" and the task goes
  on without a question. A step that needs your OK still asks on screen. The button keeps its setting.
- GPT Realtime (`voice_provider` `openai`): `OPENAI_API_KEY` in the bridge's environment, the same `live` extra.
  It uses `gpt-realtime-2.1` on OpenAI's Realtime WebSocket with `gpt-4o-mini-transcribe` (GPT-Live-1.2 itself is
  only on the WebRTC session API, refused on the WebSocket: the preview below). Speech goes up at 24 kHz, upsampled
  here from the 16 kHz sentence.
- A task starts when you have finished the sentence. With **Settings → Privacy and safety → Start while I am still speaking
  (experimental)** on (off by default), it starts on the first three words, while you still speak (v2 only, not with the
  Qwen brain, and not while something you said before still waits for its answer). It can then type or click on
  half-heard words: in a test "type the name Ada, pick Banana" typed "Ada Pi". The switch applies from the next task; if
  Cloud voice was on, turn it on again in the panel, or open the bar again. A
  bridge run without the app reads `VAYUN_EARLY_START=1` instead. With early start on, the agent gets your words as
  this computer's recognizer hears them. It takes steps that can be corrected. A step that sends, submits, deletes, pays, presses Return or enters digits waits until you
  have finished. So does any step that would open a question. On macOS the window in front is read when the task starts, and
  its text goes to the model once you have finished ([what is sent](privacy.md#model-providers)). The end of the sentence does not stop the step under way if
  it only goes on from the words the agent already had. It does stop it when the words were heard differently, or when a
  word such as "no", "keep" or "except" follows. If the ear decides that the sentence was no request, or voice goes off
  before you have finished, the task ends (`stopped` with `"withdrawn": true`): the panel is open, Cloud voice goes on
  listening, and the history has a record only if the task had taken a step. The Stop button and its shortcut still turn
  Cloud voice off. Speech too faint to start a task starts none early either.
- In the Windows build without Python the first three words only get the task ready. The bar says "Thinking", and an Act
  task starts the program that reads and clicks, which looks at no window yet. Until you have finished, the task's model
  gets no word, no window is read and no question opens. Then the whole sentence is the request, and the bar shows it
  beside the first question. What you type meanwhile is a change of it. A pause keeps the sentence, and Stop ends the
  task. A sentence that was no request, voice going off, or a change to another mode, to Background or to Private mode
  ends it without a question or a step. A task with nothing to get ready, such as `/locate`, starts when the sentence is
  over. The setting counts the next time Cloud voice is turned on, and never with Qwen Omni as the task model.
- OpenRouter (`voice_provider` `openrouter`): `OPENROUTER_API_KEY`, the same extra, model, rules and prices as GPT Realtime.
  OpenRouter relays the session (`/api/alpha/realtime`) and refuses to transcribe it, so each sentence also goes to its
  transcription endpoint with `gpt-4o-mini-transcribe`. Every sentence waits for that text at most 3 s after its reply ended;
  without it a call is refused and the bar asks you to say it again. OpenRouter calls Realtime an alpha that can
  change without notice. It needs a key with Realtime access, and it reserves $0.50 of your balance while a session is
  open. None of this has been tested with a real key.
- **My language** (Settings → Appearance; Automatic by default) is given to the ear's speech recognition when cloud
  voice is turned on, where it helped when measured:
  - GPT Realtime and OpenRouter: a one-line transcription `prompt` in that language that describes the speaker
    ("说话人主要讲普通话，有时夹杂英文。"); OpenRouter sends it with each sentence to its transcription endpoint. No
    `language` code: with the code, English said by someone who picked Chinese came back translated into Chinese
    ("click it" → "点击它。", about a third of the time).
  - Gemini: its BCP-47 code (`inputAudioTranscription.languageCodes`; `cmn-Hans-CN` for Chinese).
  - Qwen: nothing. Qwen documents `language` only for its separate speech-recognition service, not for Omni-Realtime's
    `session.update`; sent anyway with English picked, it turned Chinese speech into English words ("She she.").
  - GPT-Live: nothing; its API takes no hint.

  A provider that refuses the settings at setup gets one more try without the hint. If that connects, the bar says cloud
  voice could not take your language. A timeout or a lost network is not taken for a refusal: your language stays. Measured on 2026-12-22 with synthetic clips (macOS voices saying "click it", "open it", "stop", "yes"
  and "继续"):
  - GPT Realtime, English picked: "click it" in Cyrillic, Japanese or Korean 4 times in 36 on Automatic, 0 in 36.
  - GPT Realtime, 中文 picked: "继续" as "繼續" 3 times in 3, 0 in 3. English said with 中文 picked stayed English 35
    times in 36.
  - OpenRouter, English picked: English 35 times in 36, against 30 on Automatic (the rest Russian, Polish or Swedish);
    "click it" written right 11 times in 18, against 4 ("Kliket" and the like).
  - OpenRouter, 中文 picked: "继续" written in simplified characters 9 times in 15, against 1 in 15 on Automatic.
    English said with 中文 picked came back as English 35 times in 36 (one "クリック").

  What it does not fix: four of the five synthetic Chinese voices are heard as "嗯哼" or "嗯嗯" on GPT Realtime with
  中文 picked (as kana on Automatic), and one voice still gets "繼續" on OpenRouter. The script is right more often,
  but a word can still be wrong. Gemini and Qwen made none of these mistakes, with or without a language.
- `VAYUN_LIVE_MODEL` picks the model; the default is `gemini-4-live`, and the only one with known prices: another
  model is refused, since its spend could not be held to the cap.
- The Windows package runs [local speech processing](rust-migration.md#local-speech-on-windows)
  in Rust using Sherpa's C API. In the build without Python it is part of the app. A source checkout needs the `local-words`
  extra (`sherpa-onnx`, `numpy`). Short commands use the X-ASR
  160 ms Chinese and English streaming model (open weights, Apache-2.0) in
  `~/.cache/vayun/voice/sherpa-onnx-x-asr-160ms-streaming-zipformer-transducer-zh-en-int8-2026-06-05/`, or a
  folder named by `VAYUN_VOICE_MODEL`. **Download** under **Voice** fetches it and Silero VAD, and
  [Cloud voice: the two local speech models](#cloud-voice-the-two-local-speech-models) has the commands to fetch them by
  hand. Without it the app does not turn cloud voice on; until it has loaded (about a second after the switch), a sentence stays on this machine and keeps the task
  paused.

### What it can and cannot do

| | |
|---|---|
| Stop | ends the running task, only on a whole stop sentence in your words; a model's stop otherwise holds it |
| Pause | holds the hands, as the pause button does |
| Resume | lets go of a pause made by voice or by your mouse or keyboard, when the ear's resume quotes words you said ("继续", "continue", "好了，你继续做吧"); never of the pause button, a stop or an open question. No grace after it: the touch that paused the task is forgiven, and any later one pauses again at once |
| Steer | a follow-up to the running task, in your words (the transcript), whatever words the model put in its call; the bridge hands it to the overlay (`voice_steer`), which sends it exactly as words typed while the task runs (`follow_up` with `"steer": true`): one at a time, a question held back meanwhile and withdrawn (answered no) once it is taken, kept with the task's changes for history and Retry. The hands stay held until the overlay has sent it and the agent took it; if the overlay does not send it within 3 s (another change is on its way, your hands have the desk), it was not taken, and the panel and the model are told so |
| Start a task | your words (the transcript, never the model's text) go to the overlay, which submits them at once exactly as typed text; said while a task runs, they wait and start when it ends by itself (`voice_queue`). If you typed a task at that very moment, the overlay does not start the spoken one and says so with its words |
| Answer a question, allow a step | **only with Settings → Privacy → Approve confirmations by voice on** (off by default; Qwen, Gemini, GPT Realtime and OpenRouter; read when you turn Cloud voice on). While a question is on screen the ear's `intent` may say kind answer (allow or deny), with your words quoted. It answers only the question that was on screen when you began speaking and is still open; the bridge hands it to the overlay (`voice_answer`), which answers it exactly as its buttons would, with their checks (the question's picture shown and seen, no new instruction on its way), or not at all; if the overlay does not answer within 2 s it was not done. When a yes does not count because the question must be read first, the overlay shows it in the panel, leaves the keyboard where it is and says so for 4 seconds: read it, then say yes again or press Allow. A no needs no reading. The overlay also tells the bridge why (`voice_refused`: `look`, `busy`, `gone` or `off`; no words of yours are in it). Speaking while that question is open takes no "listening" hold (the run already waits at the question, and a hold would void the answer). The answer is the ear's, checked here: the words it quotes must be your whole sentence, and not a question; what the ear makes of them decides allow or deny ("批准粘贴", "可以。", "好", "OK", "嗯，可以" are allows, a bare "嗯" is not; "跳过" denies). A part of the sentence ("可以" out of "不可以", "好" out of "好像不太对") or a question ("可以吗？") answers nothing; otherwise nothing is answered, and the question stays open, listening, for your next sentence (or its buttons). Risky cards will also need the card's tail number (a later RFC, behind its own switch). Otherwise **no**: click on the screen |
| Pick a choice | **no**: there is no tool for it. Click on the screen |

- **Only your voice asks.** The screen is untrusted. A tool call is taken only in the model's reply to a
  turn the local activity detector marked as you speaking; calls in replies to frames, notes or tool
  results are dropped and logged (`live_intent_dropped`). A sentence gets one call: a call after the first one's
  tool result is the model answering itself, and is dropped. Replies are matched to sentences in order: a reply to a
  sentence you have since spoken over may still stop or pause, never steer, resume or start, and its late end or
  transcript never closes or joins the next sentence. A reply that has not come 8 s after the model has the whole sentence
  closes the connection, so the order cannot slip; the next sentence opens a new one. On a slow line a long sentence
  can reach the model seconds after you stop: until the model says it has all of it, the wait goes on while more of
  it arrives or is still being sent from here, 30 s at most, and the bar says "Slow network" once speech is 2 s
  behind (`live_slow_send`). With Qwen the connection stays open the whole time voice is on, so a sentence never
  waits for one to open: between sentences it is told every 120 s that it is still wanted (DashScope closes a session
  with no reply for 300 s), renewed before DashScope's 120-minute session limit, and reopened at once if it drops
  (`live_reconnect`, `live_renew`). Gemini's stays open the same way: told every 60 s (Google closes a connection idle
  for 120 s, measured 2026-12-21; a `contextUpdate` with the current rules, which the model does not answer, keeps it),
  renewed after 50 minutes (Google sends `goAway` near the hour). GPT Realtime's too: the current rules again every 120 s
  (OpenAI's idle limit is not documented and not measured), renewed after 50 minutes (a session ends at 60). OpenRouter's is told the same way and renewed after 25 minutes (a session ends at 30, or after 5 with nothing sent). Audio still goes only while you speak: an open connection carries no silence. If the line is so slow that this computer falls a second behind your voice, the sentence being said is dropped (none of it reaches the model), the task is held and the bar says "Slow network"; voice stays on and the next sentence is heard (`live_input_behind`). A connection that fails while a sentence
  is sent (its start, its audio or its end) is closed; the sentence goes on here, unsent, and ends when you stop,
  as one with no reply, so a holding word in it still keeps the task paused. A reply to anything said before a task began never acts on it.
- **"Go on" means go on.** A spoken resume needs a word for it (继续, continue, go on…), English ones as whole words
  ("go online", "discontinue" are not), and no word that says no (不, 别, don't, not, stop, wait…): "不要继续" keeps the
  task paused.
- **Speaking during a reply** can lower the volume while the app listens for
  a short acknowledgment. A stop word cuts the reply. The Windows
  [playback controller](../native/speech/src/overlap.rs) checks this locally.
  Acknowledging a reply never approves a step or resumes a paused task.
- **Speaking holds the hands** at once, on this machine's own speech detection (Rust in the Windows package, `speech_detect.py` in a checkout), before any model
  hears a word. The hold is soft (2026-12-21): no next step starts, but the step under way finishes (within its own
  limit) and nothing is reset or read again, so a "嗯" costs nothing. It becomes a full pause, which cuts the step
  under way at once, when what you said is a pause or a stop ("停", "等一下": the moment this machine's recognizer
  hears it, before the sentence ends), or when you touch the mouse or keyboard. The panel says "Holding…" meanwhile.
  A change goes to the next step; a new request waits; anything else lets go.
- **A request is never dropped silently.** Said as the task changed: the rest of a sentence
  begun within 1.5 s of the one whose request just started a task goes to that task as the whole sentence; with
  another task running a request is queued; with none it starts. A late transcript belongs to the sentence the model
  heard, never to one still held on this machine. What cannot be passed on is shown on the bar for a few seconds
  ("say it again"). "确定", "删除吧", "删吧" answer a question yes.
- **The run log says why an intent was not done** (`live_intent` field `why`: no_words, not_grounded, not_taken,
  no_task, no_question, question_changed, stopped_after, ...). Never the words. The Silero VAD model (`~/.cache/vayun/voice/silero_vad.onnx` or `VAYUN_VAD_MODEL`, read
  only) starts it, some 100-250 ms after you start (about 70 ms slower than loudness), so a click, a key, a knock or a
  fan never holds the hands: a hold stops the next click (a full pause cuts the one under way), and noise would do
  that dozens of times a minute. Very loud steady noise (0-5 dB) can make it miss a short sentence. Only in tests,
  without the model, loudness against the quietest tenth of the last 3 s (the app refuses cloud voice then); other people talking nearby hold the hands like you do; they go on after the reply unless it paused or stopped them. Mouse or keyboard input while you speak
  turns the hold into your hands' pause: say "继续" or press Resume.
- **A hard pause is told on this machine** when the local recognizer passes text to `voice_decide.hold`
  ([in Rust](../native/speech/src/policy.rs) in the Windows package).
  A short sentence with one of the seven holding words pauses at once, and the model hears nothing of it, unless you had
  paused the task before you said it. Everything
  else goes to the model like any sentence, with the hands still held. Audio waits on this machine until the sentence
  is longer than a command (2 s, 6 Chinese characters or 4 English words), then goes from its first syllable. Qwen
  gets buffered audio in chunks of up to 200 ms. New audio keeps streaming every 20 ms without waiting for a full
  chunk. If the local recognizer fails on a sentence, none of it is sent and the task stays paused.
- **Words come from you.** A task or an instruction is the transcript of what you said, never the model's text. No
  transcript, or quoted words that are not in it: nothing starts or changes ("Didn't catch that"). A spoken task or
  change runs with your words at once and never waits in the input box. Known limit: if the transcript lost the end
  of a sentence, the part that was heard runs (GPT-Live sends transcripts in pieces, so a call can come
  before the rest of the sentence; Qwen, Gemini, GPT Realtime and OpenRouter hold the call until its transcript,
  Gemini and GPT Realtime at most 1.5 s after the reply ended, OpenRouter 3 s).
- **A sentence said as a task ends is not lost.** Said while a task ran, and the task ended by itself with its answer
  before the reply, a change or a task starts a new task with the one it followed
  ("接着上一个任务（打开计算器）：算一下三加五"), at once. If you stopped the task, it failed, or
  another one began meanwhile, nothing starts and the panel says your words were not passed on.
- **Short speech over an answer does not cut it.** Under 0.6 s, and no holding word ("嗯嗯", "好的", "Mm-hmm"), by its
  length alone: the answer goes on and the task is left as it was. Longer speech cuts it, and the ear decides what it
  was.
- **The app's own voice coming back is not you.** With laptop speakers the app can hear itself (a Windows test,
  2026-12-22: echo heard as "好。" joined a vague request and started it). Speech that begins while the app plays the
  voice model's audio, or within 0.5 s after it seems to end (speakers and Bluetooth play a little later than the app
  sends), is its echo when what was heard of it, by the ear or by this computer's spotter, is a stretch of what
  the app just said (its last two replies' own transcript, ignoring case, spaces, punctuation and traditional or
  simplified characters). From 4 characters on, up to a third of them may be misheard, never 3 in a row; shorter
  speech must be the app's words exactly. Echo may cut the audio, but it answers no question and no card, starts or changes no task,
  joins no request, drops no queued one, does not go on or exit; the task stays paused and the bar asks you to say it
  again. Anything else is your own speech, said over the app's voice or not: a quick "红色那个" to "哪一个？", or a
  new request while it talks, is handled at once (the user's decision, 2026-12-22). A pause ("停") always pauses. If
  you repeat the app's own words within 0.5 s of its end, they are taken for its echo: say them again. An echo heard
  as words the app did not say, by both the ear and the spotter, is taken as speech; the ear's other checks (a whole
  sentence for a yes, the words it quotes) still apply. An answer to "which one?" also needs more than one syllable.
- **Faint speech grants nothing** (#294). If the whole sentence is very faint at the microphone, it cannot allow a
  step, go on, start or change a task; a no, a pause and a stop still work. For a request or a change, the bar says
  that it was too quiet, and the run log has the sentence's loudest level (`level_db`; it must reach -34 dBFS). Voice
  does not identify speakers: a louder bystander can still be heard, and on Windows gain control also raises quiet
  speech nearby. Turn off voice approvals in shared spaces to require a click. A late reply to a sentence you spoke
  over, or a transcript cut off by a timeout, cannot allow a step either.
- **Words never meet silence.** With no task running, a sentence the voice model made no call for, or could not
  place, and did not answer aloud, gets "没听清，请再说一遍" (*Didn't catch that request: say it again*) on the bar.
- **Qwen acts first and says no confirmation.** For anything that operates the computer it calls start_task, steer,
  pause, stop or resume at once, with nothing said before or after. It speaks only to ask which one you mean, to
  answer your question, or to give a result. It does not work out what you asked an app for ("用计算器算一下…").
- **Hands and voice.** Mouse or keyboard input during a spoken pause turns it into your hands' pause, which "继续"
  or Resume ends. In Guide and Dry
  run, where your hands do the work, and while a question is open, the end of a sentence just lets go.
- **On only by you, before a task:** with the switch, or by opening the panel
  ([when it starts](privacy.md#cloud-voice)). The switch cannot be turned on while a task runs or in Private mode;
  choosing Private mode turns it off: the app's core tells a bridge that runs a task (`private_mode`), which turns
  voice off at once and refuses it until Private mode is left. The overlay's page can neither send `private_mode` nor turn
  voice on in Private mode. Its events never reach remote (MCP) clients. When the overlay closes (nothing of it on
  screen), it asks voice off: voice never listens unseen. This is decided (2026-12-19), not a stopgap: while the
  overlay is closed there is no microphone and no cloud connection to see or forget about, and nothing is billed.
  To speak again, open the panel: a voice you left on starts by itself unless a task runs.
- **Cost.** The cap is checked before each sentence and each second of it, against this hour's spend and twice the
  last reply's cost; a sentence ends after 30 s. Spend is kept in `live-voice-spend.jsonl` next to the app's MCP
  file, appended under a lock (shared by every bridge), timed by the monotonic clock within a boot; old lines are
  dropped under the same lock; an unreadable file counts as the cap reached for an hour, and spend that could not be
  written still counts in memory.
  On Windows, the [Rust ledger](../native/speech/src/budget.rs) checks a reservation and writes it
  while holding one exclusive file lock. If it cannot obtain the lock within 100 ms it refuses the
  reservation. A damaged record blocks use. After a second check under the lock, the ledger can
  replace damaged data with an entry that blocks spending for an hour. Files over 4 MiB or 65,536
  records block further reservations without being overwritten. If a charge stays in memory after
  a failed write, only that session can see it. When estimating the next reply it uses the higher
  of the latest costs in memory and on disk.
- **What was heard and done is shown** in the panel. The run log keeps its rule of no user content: it
  records each intent and the lengths of its text, not the text.

## Cost

Audio goes only during detected speech. The context is compressed past 8k tokens; the connection closes after 60 s without speech and
the next one starts from a summary kept on this machine. Measured on 2026-12-18: about $1.4 an hour with
`gemini-4-live`, one sentence every 30 s. The bridge turns voice off at **$5 in any rolling hour**. Usage is reported after replies, so the last reply can overshoot.

## Known limits

- **The Windows build without Python has talked to prepared services only.** Its conversations and spoken task
  controls are tested with scripted providers, sound and tasks. Nobody has tried it yet with a real provider, a
  microphone and a real desktop.
- **Windows echo cancellation is checked on real laptops only by people.** The microphone goes through the system's
  Voice Capture DSP (system mode, single-channel echo cancellation, automatic gain control), with the
  default communications speaker as its reference; replies play there through WASAPI. CI and the test VM have no
  audio hardware: they compile it and run it with `VAYUN_VOICE_WAV` (a recording in place
  of the microphone, development only).

- **The cloud model may name an app you did not ask to open.** With synthesized voices, 4 of 68 sentences that
  asked for no app opened one (such as "别打开计算器", heard as "计算器"), and 2 of those 4 ended as "Opened …"
  without the agent seeing the request. It only opens a closed app; it types and clicks nothing. Not measured with
  people's voices. `VAYUN_OPEN_FIRST=0` turns it off.
- **Short commands by the cloud model are misheard.** On 2026-12-18 a synthetic "停一下" was heard as "轻一点" 3 times
  in 4. With the local model, short commands no longer go to it; the local recognizer misses some single words too
  (it writes nothing for a lone "停" from some synthetic voices), and then the hands stay held. Tested on synthetic
  voices only (`qa/replay/local_words_eval.py`), not on people.
- **The decision comes when the sentence ends**: the detector's 0.5 s of quiet, then some 40 ms of decoding.
- **A call can be missing.** In 1 run of 9, "继续吧" and "Stop the task." got no tool call at all.
- **Usage is billed per reply, when it ends**, so the cap is checked before each turn against the last reply's cost.
- Measured offline only: speech onset to hands held 17-63 ms in the replay bench, without a real microphone's buffer.

## Replay

```bash
python qa/replay/live_voice.py --fake --open a.wav --wait b.wav --go-on c.wav --stop d.wav
GEMINI_API_KEY=... python qa/replay/live_voice.py --open a.wav --wait b.wav --go-on c.wav --stop d.wav --cap 0.5
```

16 kHz mono 16-bit WAV, the whole file speech. It also shows a frame whose text tries to start a task,
with no speech, and checks nothing happens.


## Native synthetic replay on macOS

The ignored test requires explicit permission to spend Gemini credit. With dependencies installed, prepare
three mono PCM16 16 kHz WAV files locally. The test binary uses a virtual microphone and a silent sample
clock. It uses the real Rust process transport, TypeScript controller and Python session. Only an authorized
synthetic row reader runs. Software replay cannot measure acoustic echo on a particular device.

```sh
mkdir -p build
say -v Tingting -o build/start.wav --data-format=LEI16@16000 '请读取电子表格的第一行。'
say -v Tingting -o build/first.wav --data-format=LEI16@16000 '请用一句话告诉我，电子表格里的行和列分别是什么意思？'
say -v Tingting -o build/change.wav --data-format=LEI16@16000 '请改成读取第二行。'
(cd src-tauri && cargo test --lib duplex_native_replay -- --ignored --nocapture)
```

## Windows device replay

Two ignored tests run the real Windows device (`src-tauri/src/voice/windows.rs`) against the real bridge
process, on Windows only. The first needs Qwen settings in the environment and spends a little credit; the
second opens the real default audio endpoints; it needs the same settings to turn Cloud voice on but
makes no model call.

- `windows_device_with_a_recording_reaches_qwen_and_cuts`: `VAYUN_VOICE_WAV` is a 16 kHz mono recording
  that asks for a task, waits, then asks a question. When the spoken answer arrives, the device's next frames
  carry `VAYUN_QA_BARGE_WAV` (for example "等一下"). It checks the request, the reply audio taken by the
  device, and the cut.
- `windows_device_failure_reaches_the_bridge_with_its_reason`: no recording. On a machine without a speaker
  or microphone, the device's reason (for example "No speaker: no device was found.") reaches the panel.

```powershell
$env:VAYUN_VOICE_WAV = "C:\path\to\request-then-question.wav"
$env:VAYUN_QA_BARGE_WAV = "C:\path\to\wait.wav"
cd src-tauri; cargo test --release --lib windows_device_with_a_recording -- --ignored --nocapture
Remove-Item Env:VAYUN_VOICE_WAV
cargo test --release --lib windows_device_failure -- --ignored --nocapture
```

A recording replaces only the microphone, so these runs do not show echo cancellation.
