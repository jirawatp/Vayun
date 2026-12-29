[← Vayun](../README.md) · [All guides](README.md)

# Use Vayun

## Modes

| Mode | What happens |
| --- | --- |
| Act | The agent does the task. It brings the app it works in to the front, so you see what it does. It tries to ask first before sending, deleting or paying. |
| Background | As Act, with the same questions, but the app is left where it is and touching the mouse or keyboard does not pause it: you keep using the computer while it works. A step that needs the real mouse and keyboard, such as a click at a point on the screen, still asks first and brings its app forward, and while that step runs, touching the mouse or keyboard pauses it as in Act. When the task ends or you press Pause, the app you had in front comes back, unless you went to another one meanwhile or the system does not allow it. |
| Dry run | The agent plans and shows each step; nothing is clicked or typed. When it is done, **Run it for real** does the same request in Act mode. A follow-up has no such button. |
| Guide | The agent shows you each step to do yourself, with a circle where it can tell the place. On Windows it names one step at a time and looks at the app again after each one ([how](#a-guide-on-windows)). |

Choose the mode in the panel before you run a task; a task started by voice uses the mode chosen there. The app starts
in the mode you last picked. A mode another agent sets, or **Run it for real**, lasts until the app closes. Background
replaces the earlier *Work in the background* switch in Settings: if you had it on and have picked no mode since, the
panel starts in Background.

The screen's edge glows blue while the agent works, and amber when it needs you.

If you touch the mouse or keyboard while the agent works in Act mode, it pauses within a moment (in Background
mode only during a step that took over the mouse and keyboard, and not with *Pause when I use the mouse or keyboard* off). The bar says so, and
**Resume** (or ⌘P in the panel) continues; with Cloud voice on, so does saying "继续" (it goes on at once, and
touching the desk again pauses it again). What you pressed to start the task or to resume doesn't count, and neither do
the agent's own clicks. While the agent is in the middle of one of its own steps, your input cannot be told apart from
its clicks and keys: if you keep going, it pauses once that step ends; to stop it at once, press **Esc Esc**. Turn it
off in Settings → Privacy and safety.

### Notes for one app

Keep short notes the agent follows in one app, for example Mail: *Sign emails with 'Best, Sam'*. Add and remove
them in Settings → Notes for one app. A task gets an app's notes when its request names the app, or when that app
was in front as you last opened the bar (on macOS and Windows). In Private mode it gets those of the app you picked and
no others. Other tasks never see them. You can keep notes for 10 apps, 5 notes per
app, 200 characters per note. The check before risky steps never reads notes, and the agent is told that
notes change no confirmation. *Never send notes* keeps them stored and sends none.

### How sure is "asks first"?

**In the Windows app** (the build without Python) every step asks: each look at a window, and each click, keystroke
or text. No setting turns that off, so Settings → Privacy shows the two confirmation switches on and fixed. A yes
covers one step. Only an agreement for repeated clicks covers more, and it names its area and limits. In the Demo,
which sends no input, you can change both switches. What follows about them is for the other builds.
“Pause when I use the mouse or keyboard” works in all of them.

In Settings → Privacy, the two confirmation switches and “Pause when I use the mouse or keyboard”
take effect in the running task, including a task driven over MCP. Each new step uses the saved settings.
An open question still needs your answer. A paused task waits for Resume. Turning on per-step approval
ends any agreement for repeated clicks. A connected client such as Codex may ask for permission separately.

Vayun judges whether a step is risky only from the words the agent uses to describe it. This catches most
risky steps and misses some. For a hard guarantee, turn on Settings → Privacy and safety → *Ask before every
click or keystroke*. With it on, every step that changes anything waits for you.

For your first try, open an app with nothing sensitive in it. Before you allow a step that sends, pays or deletes, check
the target and the content yourself.

### What a step is called on Windows

A step in the bar names the app and the kind of step. Beside them, in quotes, stand the words that the agent chose for
it, in [your language](#my-language): `Notes · click · “Open the File menu”`. The question about the step ends with the same words and
says whose they are, the model's or those of the agent that is connected. They are its claim. What will happen is the part before them:
the app, the action and the target. Words such as *delete* or *pay* add a warning to the question. No words take a
warning away.

### A dry run on Windows

The model may look at one app before it plans. Vayun asks first, and the question says what the model gets. Say no, and
the plan is made from your request alone. Each step in the bar shows the app, the kind of step and the model's own words
in quotes. A step without such words shows the text it would type or the keys it would press. Nothing is clicked or typed.

### A guide on Windows

The first look at an app asks. That yes also covers up to 15 more looks at the same app within five minutes, one after
each step you do, and the question says so. You do every click and type every word yourself: a guide sends no input, and
using the mouse or keyboard does not pause it.

- The step stands in the bar in the model's own words. A circle on the main screen shows the place, if the model could
  tell it from the look. The circle goes when you scroll, press a key, click elsewhere or change the window, because the
  place may be wrong by then. The words stay.
- A click in the circle finishes a step that takes one click. For any other step press **Next** when you are done.
- The next look waits until the app is in front again. An open menu cannot be looked at, so a step names the menu and
  its entry together.
- Pause, and a change of the request, end what the yes covers. The next look then asks again. A step that you leave
  alone for ten minutes ends the guide.

## Change course mid-task

Type in the panel while it works ("not 30, make it 20") and press Enter: the agent
reads it before its next step. Clicking and typing in the panel is using the mouse and keyboard, so the agent
usually pauses meanwhile: press Resume once you have sent it. A question open then is withdrawn and asked again
only if still needed, and so is a guide's pointers. Words the agent did not get to before it finished come back
to the box. Retry, a follow-up and the history keep the changes it read. The classic agent cannot do this and
says so: stop it and start again.

## Windows direct input to controls (preview)

Turn on **Settings → Privacy and safety → Send input directly to controls (Windows)**
before starting a task. The agent can click or type in supported controls even when another window covers
them. Global mouse and keyboard input and repeated clicking are disabled. If a control requires the foreground,
the agent needs your help. Keep the window open and restored. Apps may bring themselves forward.
**Pause when I use the mouse or keyboard** still pauses the task in Act mode if enabled. In Background mode you
can go on working: only a step for the very window you are using is held back, and the agent looks at it and asks
again. This switch is
off by default and leaves your confirmation settings unchanged. In the isolated native Windows build it works with
every task model. One that accepts no images gets the controls of the window
[as text](privacy.md#text-of-a-window-for-models-without-pictures). If a window reports none, the task ends with a
message instead of taking your mouse.

## Visible pixels only (Windows)

Vayun normally asks Windows for the buttons, fields and text that an app reports about itself, as a screen reader
does. Turn on **Settings → Privacy and safety → Visible pixels only (Windows)** to stop that. Vayun then works from a
picture of the window in front, with the text that Windows recognizes in it on this PC. A step that names no app uses
[a picture of the whole screen](privacy.md#one-whole-screen-on-windows), with a question of its own. The switch is off
by default and is shown only in the Windows build without Python. Changing it ends a running task.

While it is on:

- **No Background mode and no direct input to controls.** They need an app's own controls. Such a task gets a reason
  and no question. Choose Act.
- **No names or states of controls.** Only text that is visible in the picture counts. Vayun cannot tell whether a
  switch is on, and it refuses a step that depends on that.
- **Password fields are often not recognized.** Each question for typing says so. Look at the cursor before you allow
  it. Text is not pasted into a field that Vayun cannot recognize, which is most of them.
- **A step that sends, pays or deletes needs new text as its proof.** A picture that only changed does not count. A
  plan without such a text stops before its first click.
- **The window has to be in full view.** If another window covers it, or it moves or changes while a question is open,
  nothing is sent and Vayun looks again.
- **The local search and its repeated clicks stay.** They [look at pictures alone](local-model.md), also without this
  setting. The search is on when the files of its model are on this PC. The repeated clicks need a switch when you
  start Vayun.

Vayun still uses the names of running apps, the titles of windows and the Start menu to find the app you name.
[What was checked](../qa/windows-runtime/visible-pixels.md) lists each rule.

## Shortcuts

| Action | macOS | Windows and Linux | Works |
| --- | --- | --- | --- |
| Open the panel / back to the pill | ⌥Space | Alt+Space (Linux: Ctrl+Shift+Space) | anywhere |
| Stop | Esc Esc | Esc Esc | anywhere, while a task runs |
| Pause / resume | ⌘P | Ctrl+P | in the panel |
| Microphone | ⌘D | Ctrl+D | in the panel |
| Act / Background / Dry run / Guide | ⌘1 / ⌘2 / ⌘3 / ⌘4 | Ctrl+1 / 2 / 3 / 4 | in the panel |
| Allow / skip a confirmation | ⌘↩ / ⌘⌫ | Ctrl+Enter / Ctrl+Backspace | in the panel |
| Run again | ⌘R | Ctrl+R | in the panel |
| History / Settings | ⌘Y / ⌘, | Ctrl+Y (Linux: Ctrl+H) / Ctrl+, | in the panel |

On Windows, Ctrl+Shift+Space opens the panel too, until you set your own key. Use it if another app has taken Alt+Space.

Each button in the overlay shows its shortcut. The pill shows only the open key and Esc Esc, because the other keys
work only while the panel has the keyboard.

While the agent thinks or works without Cloud voice, the pill says **Not listening**. Expand it to type a change.

Change any of them in Settings → Shortcuts: click a shortcut and press the new keys. Esc Esc is fixed. Settings →
Shortcuts → *Show shortcuts on buttons* hides the key caps.

## Appearance

Settings → Appearance has three choices, each independent of the others:

- **Show mascot** (on by default): Glide the owl or your [personal mascot](#personal-mascot) shows how the task is
  going. Click it to open the bar, or drag it anywhere on the screen. It stays there. Right-click it and choose
  **Hide until next start** to send it away until you open Vayun again, or until you turn **Show mascot** off
  and on. While the agent clicks and types, clicks pass through it.
- **Bar position**: **Top of screen** (default) or **Under the menu bar icon** (**By the tray icon** on Windows). On
  Linux the bar opens at the top either way. When a step uses the shared mouse, its clicks pass through the bar for
  up to 3 seconds; the bar's own buttons cannot be clicked meanwhile. **Esc Esc** still stops the task, unless that step
  presses keys itself.
- **While a task runs**: what the bar shows, from the next task you send:
  - **Current step** (default), the pill: one steady line. It never changes width or jumps.
  - **All steps**, the panel: every step with a tick, the full answer, earlier turns, and a box to follow up. When the
    task ends, also after a stop or a failure, open the panel or click the mic to say the follow-up. A line under the box
    says whether dictation is listening.

<table>
  <tr>
    <th width="50%">Pill</th>
    <th width="50%">Panel</th>
  </tr>
  <tr>
    <td valign="top"><img src="../assets/appearance/pill.png" width="100%" alt="The pill during a task: the current step, Choosing PDF, with the step count, time, an expand button, Pause and Stop."></td>
    <td valign="top"><img src="../assets/appearance/panel.png" width="100%" alt="The panel after the task: four ticked steps, the answer Saved Q3-revenue.pdf to Desktop, and a box to follow up."></td>
  </tr>
</table>

Press **⌥Space** to open the panel and type there, and again to go back to the pill. To start in the panel
instead, choose **All steps** under "While a task runs".

The box grows with your request. **Enter** runs it and **Shift+Enter** starts a new line.
On Windows a request can hold 16 KB of text, together with what you change while it runs. A line under the box says
how much to take out when it is longer, and nothing is sent.

**History** opens your finished tasks inside the panel. Click one to see its whole request and its result. **Edit and
run again** puts the request back in the box and turns dictation off, so that it does not replace the request. Turn it
on again with the microphone button: it listens once the box has no text you typed or put back. Cloud voice stays on, and a task you say to it still starts.

### Personal mascot

To use your own character, put `mascot-spritesheet.png` next to [settings.json](privacy.md) and restart Vayun.
On Windows, the folder is `%APPDATA%\com.jirawatp.vayun`. Use a transparent 1536 × 2288 PNG up to 8 MiB.
The grid has eight columns and eleven rows of 192 × 208 pixels with no gutters. Start each row on the left.

| Row | Frames | Pose |
| --- | --- | --- |
| 1 | 6 | Idle and blink |
| 2, 3 | 8 each | Run right, run left |
| 4 | 4 | Wave for a question |
| 5 | 5 | Jump for success |
| 6 | 8 | Bring hands together and bow |
| 7 | 6 | Present a guide step |
| 8 | 6 | Think |
| 9 | 6 | Tilt head to listen |
| 10, 11 | 8 each | Look around to the right, then left |

When Vayun asks for permission, a bubble beside the mascot shows up to three lines of the question.
Click the bubble or the mascot to read the full question and answer in the panel. This opens the panel
without approving a step. Pictures and text read from the window stay in the panel. The bubble disappears
when you answer, pause or stop. A question being handled by your MCP client stays in that client.

The character uses a still pose when the system requests reduced motion. The looking-around animation
uses the Drive step title as a hint and does not verify what the agent is doing.
Remove or rename the file and restart to return to Glide. An unreadable image also falls back to Glide.

### My language

Settings → Appearance → **My language**: Automatic (the default), English, 中文（简体）, 日本語, 한국어, Español,
Français, Deutsch or ไทย (Thai, `th-TH`). Speech support depends on the provider.
Automatic leaves each model to tell your language from what you say and type. Pick yours when it
guesses wrong, for example when a short English request gets Chinese steps, or when cloud voice writes "继续" as "繼續"
or hears "click it" as another language. A picked language:

- is named to the task model with each request, which then writes its step titles and answers in it;
- is given to cloud voice's speech recognition as a hint (GPT Realtime, OpenRouter and Gemini) the next time you turn
  cloud voice on. Qwen and GPT-Live are not told and still guess ([why](live-voice.md#setup));
- is named to the Qwen Omni brain too, when it decides the task;
- is the language the microphone's speech recognition listens in, instead of your system's.

The language's name goes to the model providers you already use, with your request or your speech. A task another
agent starts through MCP goes without it.
