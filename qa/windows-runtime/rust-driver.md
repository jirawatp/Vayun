# The Windows desktop driver in Rust

29 December 2026. The Windows x64 app starts no C# program to see and
use a window. The driver is a mode of `vayun.exe`, written in Rust. The
client that asks it is almost unchanged. **Nothing here ran on real
Windows.** The code was compiled for `x86_64-pc-windows-gnu` and tested
under Wine 9. The release uses MSVC, and Wine replaces every system
service.

## What it replaces

| Before | Now |
|---|---|
| `computer-use-driver.exe` and its worker processes | `vayun.exe --desktop-driver` |
| `computer-use-capture.exe` | A thread of the same process |
| `computer-use-child-session.exe`, `Interop.NativeUIA.dll` | Nothing. The app never asked for them |
| `vayun-screen-stream.exe` (region capture) | `vayun.exe --desktop-stream`. The area mode of repeated clicks starts it after the person's yes |

The reference is openJiuwen computer-use at
`a42ba925ad758566959737faf4af3d5f4f3e957c`, folder `os_adapter/windows`,
with [Vayun's patch 0002](../../scripts/computer-use-patches/). It is
Apache-2.0. Every ported file says so at the top and is listed in
[`adapted-code.json`](../../scripts/adapted-code.json). The region stream
is ported from Vayun's own `ScreenStream.cs`. The [code](../../src-tauri/src/desktop_driver/)
has about 15,000 lines without its tests. The C# folder has 41,335.

There is one Windows app, and it holds no code for the C# driver.

## How it runs

- The app starts its own program file again, in a job object, with two
  pipes. Of the environment it passes on only seven names of folders, such
  as `SystemRoot` and `TEMP`. The mode is chosen before the app reads a
  setting or a key. A second argument, or a start by hand, ends
  it with code 2.
- The two sides speak the same protocol 6 as before, one JSON object per
  line. The driver has no settings, files, keys, network or log. It shows
  nothing but the blue cover during a drag in a covered window.
- It ends when its pipe closes, when the app ends, or when the app ends
  it. The app does that 900 ms after a cancel at the latest.
- One driver serves one task. It starts when the app asks its first question,
  and until the answer it is only asked what it can do. It then lists the names,
  takes the pictures and does the inputs, and ends with the task, on a No, on a
  Stop, and after a minute without a command. Only after a task of a connected
  agent it stays up to 10 seconds for the next one, and forgets the windows it
  was asked about. It does not stay after an error or in Private mode. The local
  search and a run of clicks have a driver of their own.
- When it starts, it asks the shell for the name of a program that does not
  exist, so that the shell is ready for the real names. The list before a task
  waits 180 ms for such names, the one of the picker in Settings 2.5 seconds.
  If the request names an app of the short list, the app asks for the long one
  too: the app that is meant can be the one without a name.
- Between two pictures it keeps the graphics device and the memory for the
  pixels. After 10 seconds without a picture it gives both back. A failure that
  can be the device's own ends them at once.
- After an input, a picture waits half a second as before. If the input was only
  a message to one window and the driver has a picture from before it, a second
  capture watches the window meanwhile. The wait ends when the window looks
  different and drew nothing new for 80 ms. The picture itself always comes from
  a capture that starts after the wait and after every check.
- It stays a separate process on purpose. A call into another program or
  a graphics driver can hang, and only the end of a process ends that call.

## The subset

| Method | What it does |
|---|---|
| `hello`, `begin`, `finish`, cancel | As in C#. With `"pixelsOnly":true` in `hello` the session offers and takes no `elements` and no input in a covered window, see [Visible pixels only](visible-pixels.md) |
| `inspect` | Running apps, windows with one exact title, the windows of one app, a point in a covered window |
| `capture` | One window, or one [whole display](#one-whole-display), as a PNG. Of a window also [a digest](#a-look-right-before-an-input), with the PNG or alone |
| `execute`, window in front | Click, double click, right click, scroll, drag, text, keys |
| `execute`, a point of a display | Click, double click and right click on the one window that the app names |
| `execute`, covered window | Click, double click, right click, scroll and drag, by messages to that window only |
| `elements` | The controls of a window, the proof that one of them is still the same, and actions on it. The app presses, switches, selects, opens and focuses. It never sets a value or scrolls this way |

The app never sent the rest, so it is not ported: starting programs,
bringing windows to the front, menus, WPF targets, one capture of all
displays together, the drawn agent pointer, and the helper processes that
watch and restart each other.

## Differences from the C# driver

**It refuses more.** Unknown means refuse, with one exception that is named below.

- A held Ctrl, Alt, Shift or Windows key stops input. C# borrowed the key.
  The driver never releases a key or button it did not press.
- A window that is known to hide itself from captures (display affinity) gets
  no picture, no list of controls and no pointer input. This is the exception:
  if Windows does not answer that question, nothing is refused. It may not
  answer for ordinary windows, and it leaves protected content out of every
  picture itself. A list of controls has no such protection, and C# never
  asked. A cloaked window gives no picture.
- A window that moved or changed its size during a gesture stops it. C#
  followed the window. A window with another scale than in its picture gets no
  pointer input either.
- Every point of a drag must be on a display, and the pointer must not be
  confined by another program.
- A native password field gets no text and no paste. Password fields that a
  browser, WPF or a store app draws itself are not recognised. C# checked none.
- Text over 4096 UTF-16 units is refused before the first character. So is
  text that cannot fit in the time that is left.
- In a covered window, WPF windows, menus and disabled controls are refused
  by the driver itself. If the cover for a drag cannot be shown, there is
  no drag.
- Rights are tested again directly before the first event.
- A click or a key goes only to a control of the approved window's own process.
  C# looked only at the window. The one window with two programs that can be
  used is the frame of a [store app](#store-apps).

**It fails differently.**

- A capture that fails without doubt about the window costs one read. The
  C# driver had a second capture method for this, whose pictures the app
  then refused.
- There are no helper processes. If the graphics driver hangs, the app ends
  the whole driver. If the driver dies in the middle of a drag in a covered
  window, the app asks that one window, once, to drop the press. In C# a
  second process did that.
- A press put into the queue of a covered window can wait there longer than
  the request to drop it. After a stop the driver therefore looks for that
  press first, about 0.1 seconds at most if the program answers. If it never
  shows, the reply says that the clean-up failed. By reading, C# called that
  complete.
- An app has one second to answer a press on one of its controls. C# set no
  limit. Then the result is unknown, the step fails, and the task goes on
  after a new approved read. In a covered window it ends the task.
- After a panic in a gesture, or if Windows does not confirm that the driver
  left the window's input queue, the clean-up counts as failed too, and only a
  new driver process gets more work.
- A refusal before the first event is an error. The app still tells the
  person that input may have been sent, as before. In a task that started in
  Background mode it reads the window again and asks again.

**It looks different.**

- Pictures have no transparent corners, and another method makes them
  smaller. Their bytes never equal those of C#.
- The list for the Private mode chooser no longer carries a `scope` field.
  The app refuses a list with that field, so by reading, the chooser could
  not work with the C# driver. Nobody confirmed that on Windows.
- An app can be asked for by the name Windows shows, also in the first
  request.
- Swapped mouse buttons are translated for the window in front. The app
  now takes the right physical button for the driver's own in a drag.
- Waits are close to what is asked. .NET rounded them up to about 16 ms.

## The app against its driver

[`joined.rs`](../../src-tauri/src/native_agent/desktop/driver/joined.rs)
runs the app's own client code against a real second process, on a window
of a third program that says what it got. The test program plays all
three parts. All but the last one move the real pointer. They only run in
Wine and in the [hosted check](#the-hosted-check). Anywhere else they say
that they were skipped and return.

| Test | What was shown |
|---|---|
| Window in front | Each after its own approved picture: click, double click, right click, scroll, drag, text, a key combination, a click without an app name and a move of the pointer. The window got exactly these events |
| Changed window | Other pixels, another title or another place after the approved picture: no event |
| Ways to read | Direct tasks, one approval for several pictures, a first question, a locator, Private mode |
| Located button | One click for one approval. Three clicks of a watched button through one driver, each with a new picture |
| Covered window | The same gestures for a window under another one. The window in front, the pointer and the buttons did not change |
| A step that takes over | The covered window came forward and got a click as the window in front. The other window then had the focus again, after one request. The first window was read behind it once more, with the title it had by then. A window that had closed did not come forward |
| Stop in a drag, in front | One press and one release, not at the end point, and no button left down |
| Stop in a drag, covered | One press, no release, one request to drop it, and the window no longer holds the mouse |
| Driver ended in a drag | The same, from the app |
| Area mode | Four clicks on a block that jumps after each press, for one agreement: with pictures of the driver only, with the stream, and with a stream that cannot capture. The window got exactly these presses. Another title, place, app in front, pointer position, a stop and a missing block each end the run with their own reason. The stream ends with its owner and with the driver ([tests](../../src-tauri/src/native_agent/desktop/locator/area/tests.rs)) |
| App ended | The driver ended too |

After each stop the driver process was gone. The driver started no other
program. Other tests cover a closed pipe, a broken line, a parent that ends
while the pipe stays open, and each kind of permission the app asks for.

**What was not real.** Wine cannot take a picture of a window. The test
window therefore has a painted picture, and everything before and after the
pixels is the code that ships. Wine also does not say whether a window is
cloaked. The tests take that as no, the released code refuses. OCR does not
work in Wine either. [Whole tasks](visible-pixels.md#the-whole-path-with-a-failing-adapter),
with reads of text and the loops around a watched button and in an area, get
fixed lines for painted patterns, and a function in place of the local model.

A `vayun.exe` built for the test answered the offline driver benchmark
(`--native-bridge --probe-driver`) with its own second process. Wine lacks
one library that the app needs for its glass effect. A stub took its place.

## The hosted check

[`windows-desktop.yml`](../../.github/workflows/windows-desktop.yml) runs
the same tests on a Windows runner of GitHub, with real input and with
pictures from the compositor. It replaces the Windows part of
`background-mode.yml`. A pull request that changes the driver or its client
starts it, and so does a manual run of `tests.yml`. It needs no secret. [Which old case is where](driver-cases.md).

The tests ask `testbed::real_input` first. It says yes in Wine, and on
Windows only with `VAYUN_TESTS_USE_THIS_DESKTOP=hosted-runner` on a runner
that says it is hosted by GitHub. With the variable set anywhere else the
tests fail instead of sending input. **Do not set it on a computer in use.**

On Windows no picture is painted by the driver. The test window draws the
same pattern itself, and the picture must match it in every pixel. More than
in Wine:

- the two picture tests that are ignored elsewhere;
- the region stream of a visible window, with a picture that changes and a
  window that moves away;
- the controls of `charmap.exe` or `winver.exe`, read through UI Automation;
- the app's own list of the covered `charmap.exe`, for a model without pictures,
  and its checkbox switched by the number in that list. In Wine the same test
  runs on the planted tree.

`scripts/test-windows-desktop.ps1` gives each test its own process and at
most four minutes, ends only what it started, and lists every test with its
time. Only the last two may skip themselves, on a Windows without these
programs. **The job has not run yet.** It is written from the documentation
and its script was tested with a stand-in for the test program.

## Reproduction

```text
cargo clippy --offline --locked --manifest-path src-tauri/Cargo.toml --target x86_64-pc-windows-gnu --tests -- -D warnings
cargo clippy --offline --locked --manifest-path src-tauri/Cargo.toml --target x86_64-pc-windows-gnu --features mcp-launcher,portable-demo --tests -- -D warnings
cargo clippy --offline --locked --manifest-path src-tauri/Cargo.toml -- -D warnings
cargo test --offline --locked --manifest-path src-tauri/Cargo.toml --target x86_64-pc-windows-gnu --lib --no-run
wine vayun_lib-*.exe --exact <names in 8 shards> --test-threads=1
cargo test --offline --locked --manifest-path src-tauri/Cargo.toml --lib
python -m unittest discover -s scripts/tests
```

| Suite | Result |
|---|---|
| Clippy, Windows GNU target, the app | Passed |
| Clippy, Windows GNU target with the MCP launcher and the demo, and Linux | Passed |
| Application library under Wine | 2,581 passed, 24 ignored |
| Application library on Linux | 1,565 passed, 7 ignored |
| Script tests | 401 run, 7 skipped, none failed |

The numbers are of the build that has the driver, the lists of controls, the
local tools, visible pixels only, the whole screen, store apps, work beside
the person and the changes of [round 23](optimize-23.md) together. The tests share one display, so a full run takes several
minutes and a loaded PC can need a second try for tests that ran out of time.

## Store apps

Calculator, Settings and other store apps show a window of their own process
inside a frame that belongs to `ApplicationFrameHost.exe`. The approval names
the frame. The app inside counts as part of it only if all of this is true:

- the frame has the class `ApplicationFrameWindow`, and its process is the
  `ApplicationFrameHost.exe` of the Windows system folder, by its full path;
- exactly one visible window of the class `Windows.UI.Core.CoreWindow` lies
  directly in the frame, and it belongs to another process.

A picture remembers which window and which process that was, with the time the
process started. A click from the picture, and every check before an input,
needs the same frame and the same app again. So does a background task before
it brings its window forward, and when it reads that window again later. The
rights of both processes are tested. Any other window with two processes stays
refused, and so does a third program inside the frame. The app and the driver
each look for themselves ([`store_app.rs`](../../src-tauri/src/store_app.rs),
[`whole.rs`](../../src-tauri/src/desktop_driver/directory/whole.rs)).

One case stays refused that C# allowed: a gesture in a covered store app while
another store app is in front, because one process owns both frames.

## One whole display

For a read without an app the driver takes one display, by the name Windows
has for it. C# took all displays as one picture. The reply names a display and
no window, so it never counts as the picture of an app.

A click from such a picture names the window and the process that the app
found at the point and showed in its question. The driver sends it only if all
of this is still true: the displays are as they were in the picture, the window
at that point is that one, both it and the program in front may get input from
the app, it does not hide itself from captures, and no other program holds the
mouse. The window need not be in front and is not brought there. Before that
the app compares the pixels around the point with those of a new picture. See
[`capture/display.rs`](../../src-tauri/src/desktop_driver/capture/display.rs) and
[`input/pointer.rs`](../../src-tauri/src/desktop_driver/input/pointer.rs).

## A look right before an input

Before an input the app takes a new picture and compares it with the one that was approved. In a covered window it does
that after the input too. Nobody looks at these pictures, so the driver no longer packs them. It sends a digest of the
pixels ([`capture/digest.rs`](../../src-tauri/src/desktop_driver/capture/digest.rs)).

- The picture is still taken, at the same moment and with the same checks before and after it. Only the packing is left
  out. The app still compares the window, the size and the place itself, and asks for a new capture each time. An answer
  with the id of the approved picture is refused, also before a click on a whole display.
- `"digest":"beside"` in a `capture` gives the PNG and the digest, for a read that an input can follow. `"digest":"only"`
  gives the digest and no PNG. `hello` offers both as `nativeCaptureDigestV1`.
- The digest is SHA-256 over the name of its rule, both sides, the number of bytes and the rows of the scaled picture. A
  row like the one above it counts as one byte. It is made from the very pixels that would be packed, so two digests are
  the same exactly when the PNG files would be. There is no tolerance.
- If the driver does not offer it, or the approved picture came without a good digest, the PNG files are compared as
  before. An answer to `only` without a good digest, or with a PNG, is refused and nothing is sent.
- A click on a whole display still compares two pictures: it looks at the pixels around the point and not at all of them.

What is packed for one step, counted in the tests with a real driver process:

| Step | Pictures taken | Packed before | Packed now |
|---|---:|---:|---:|
| Read and click, window in front | 2 | 2 | 1 |
| Read and click, covered window | 3 | 3 | 1 |
| Task with two inputs in front (Act, Drive, Private) | 5 | 5 | 3 |
| Background task with two inputs | 7 | 7 | 3 |

One comparison at 1280x720 in a small program, from the scaled pixels to the answer in the app through a pipe. Both ways
in turn, 41 times, median in ms (`x86_64-pc-windows-gnu` under Wine, app code at level `z`, 4 processors shared with other
work). These are not Windows numbers:

| Picture | With a PNG | With a digest | Bytes, PNG | Bytes, digest |
|---|---:|---:|---:|---:|
| Almost empty | 5.8 | 1.1 | 5,951 | 206 |
| Window with some text | 11.3 | 2.1 | 109,135 | 206 |
| Page of text | 19.0 | 2.1 | 194,923 | 206 |
| Photograph | 40.2 | 2.5 | 686,331 | 206 |

The digest beside a read costs 0.1 to 1.5 ms there.

The same comparison through the real app code and a real driver process, with everything around the picture (`begin`,
the checks of the window, `finish`). The test driver paints the picture, so the time that Windows needs to deliver one is
missing. Three runs of 41, lowest and highest median in ms, built with `native-release.toml` but without LTO. These are
not Windows numbers either:

| Picture | With a PNG | With a digest | Read without a digest | Read with one beside |
|---|---:|---:|---:|---:|
| Almost empty | 10.2-11.3 | 5.8-6.5 | 10.3-11.2 | 10.6-11.4 |
| Window with some text | 15.9-16.2 | 7.1-7.4 | 15.8-16.3 | 17.1-17.4 |
| Page of text | 23.0-24.7 | 7.0-7.6 | 23.0-24.6 | 23.9-26.0 |
| Photograph | 43.4-44.9 | 7.7-8.1 | 42.9-44.8 | 44.8-46.8 |

So a comparison saves 4.5 to 37 ms, and a read that an input can follow takes 0.2 to 2.0 ms longer. A processor without
instructions for SHA-256 takes about four times as long for the digest (5.8 and not 1.5 ms for all 2,764,800 bytes, with the code
that the same library has for them).

## What needs real Windows

No speed, memory or size was measured on Windows, and nothing was compared
with the C# driver side by side. The Phase 2 gate stays open. What was made
faster, and how each part can be seen on Windows, is in
[optimize-23.md](optimize-23.md).

1. **Pictures.** First the [hosted check](#the-hosted-check). It covers one
   plain window at 100%, and whether Windows says anything about an ordinary
   window that [allows pictures](driver-cases.md#what-real-windows-can-do-differently-from-wine).
   Then: maximized, snapped, borderless and store apps, mixed scaling,
   Windows 10 and 11, no graphics card, remote desktop, HDR.
   Calculator and Settings: read, click, type and scroll, in front and
   covered. The tests build such a frame from two ordinary programs.
2. **Time.** Read, picture and click must fit in the one second a watched
   button allows. Compare `--probe-driver` with the last C# build.
3. **Input in front.** Swapped buttons, first of all in a drag. Displays left
   of or above the first one. The lock screen, a User Account Control
   prompt, elevated windows, text through an input method, 200 characters
   within the limit, Stop in a drag.
4. **Covered windows.** Chromium, Electron, Qt and WinUI programs, a person
   who types in Thai, Japanese or Chinese meanwhile, a drag into a program
   that takes files, the cover during a drag, and a driver ended in a drag.
5. **Controls.** All of `elements`: Wine refuses UI Automation there. The tests
   use a tree made of values instead ([`planted.rs`](../../src-tauri/src/desktop_driver/elements/planted.rs)).
   Above all password fields in browsers and WPF, and the time a list of a large window takes.
6. **Processes.** Only `vayun.exe` twice and WebView2 during a read and a
   click, no .NET library loaded, nothing left after the app ends. Whether
   security software objects to one unsigned program that captures and clicks.
7. **The capture border.** Shown for a moment, never in the picture, gone
   after a stop.
8. **A whole display.** Read it without an app, with one and with two displays
   and different scaling. Click Start, an icon near the clock, the hidden
   icons and an icon on the desktop. The question must name `explorer` and the
   part of Windows. Open a menu or let a message appear over the point before
   the yes: no click. Vayun's own windows must be missing in the picture.
9. **The area mode.** The [click benchmark](../live/click_bench/README.md#in-the-windows-app)
   from the bar: clicks a minute, the age of the pictures, the border of the
   stream around the display, and one end each by mouse, key, Esc and another
   app in front.
