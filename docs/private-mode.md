[← Vayun](../README.md) · [All guides](README.md)

# Private mode

Turn on Settings → Privacy and safety → *Private mode*, then pick the app to share from the list of running
apps. The agent then works in that app only. The task is not written to History. While a task runs, the
pill and the panel show the app, for example "Sharing: Mail". With Private mode on and no app picked, a task
does not start. The bar says to pick an app, and Settings opens at Privacy and safety. A task from another agent
through MCP is turned down with the same reason.

Before each step runs, Vayun checks the step's Python code. The check passes a step only if every use of
the desktop is `computer.app("Mail")`, with the name of the app you picked. It refuses:

- screenshots and reads of the whole screen,
- other apps, an app chosen by number or window title, and the app list,
- clicks and keys sent to the whole screen instead of to the app,
- imports, class statements, class patterns in `match`, and `str.format`,
- builtins outside a short list of plain ones such as `len` and `print`, for example `type`, `getattr`,
  `eval` and `exec`,
- names that start with an underscore, and generator, coroutine, frame and traceback attributes such as
  `gi_frame` and `f_globals`.

A refused step does not run and is not shown. The model is told which app it may use. In Dry run and Guide,
steps that click or type never run, and they are shown as before. Steps from another agent through MCP get the same check.

Windows on top of the shared app stay out of its screenshots. openJiuwen captures one window's own pixels:
ScreenCaptureKit on macOS, Windows.Graphics.Capture or PrintWindow on Windows, XComposite on X11. This is from
reading openJiuwen's source. It was not tested on each system.

## In the Windows build without Python

The Windows app that has no Python runs no code of a model. The model can only name one of a few actions, and
Vayun checks the app in each of them against your pick, letter for letter. This holds for every task model you
can save, on this PC or elsewhere, for tasks from the bar and from another agent through MCP:

- **The first question names the app** and says that its name goes to the model. For a hosted model it also names
  the provider and the model. No list of apps goes along, and of your [saved notes](using.md#notes-for-one-app) only
  those for the picked app, whatever else the request names. The question says how many. A task from the bar that goes on from
  the one just finished sends the previous request and its summary, and the question says so.
- **Each look asks again.** It takes the picked app only. If another app is in front, the look fails. A hosted
  model that accepts images gets that window as a picture, and so does a local one in Act from the bar or in
  a background window. Any other model gets the controls of that window
  [as text](privacy.md#text-of-a-window-for-models-without-pictures). In a guide one yes covers up to 16 looks at the
  picked app within five minutes, as its question says. A Dry run looks at it once at most.
- **A step for another app is refused**, and it is not shown. A plan with one such step is refused whole.
- **Background input and Background mode work here too.** They use only a window of the picked app. In Background
  mode a step may ask to take over your mouse and keyboard, and brings only that window forward.
- **No realtime task model runs.** Qwen Omni and Streaming are set aside, and the chat model saved in
  Settings → Models takes the task. The first question names it.
- **Turning Private mode on, or picking another app, ends the running task.**

With [Visible pixels only](using.md#visible-pixels-only-windows) on, every model gets recognized text or a picture
instead of the controls, and Background mode is refused, also for the picked app.

A hosted model means that the pictures of the picked app leave this PC. To keep them here, pick an Ollama or
LM Studio model. See [what goes where](privacy.md#window-pictures-for-hosted-models).

## What Private mode does not guarantee

- **Code written to get past the check could still reach another app.** The check reads the code text before
  it runs. The code then runs as Python with Vayun's rights, and openJiuwen has no setting that limits it
  to one app. The check refuses only the routes listed above. Python may have other routes that the check
  misses.
- **Saved methods for the shared app run code the check does not read.** openJiuwen can add methods saved
  for an app, for example by an earlier task, to `computer.app("Mail")`. From reading openJiuwen's source,
  those methods act on the shared app, but their code is not checked.
- **What the shared app shows goes to the model**, including anything from another app that it displays, such
  as a pasted screenshot or a quoted message.
- **Guide mode can place a circle off its target**, because Guide circles use whole-screen coordinates and
  Private mode refuses whole-screen screenshots. The Windows build without Python is not affected: a circle there comes
  from the look at the picked app's own window.
