# What round 23 made faster and smaller

29 December 2026. **No number for the code of today is from real Windows.** They come from a Linux container: cross builds for
`x86_64-pc-windows-gnu`, tests under Wine 9, counters in tests, and small programs around the real code. The few records of
older builds from a PC are named as such. The release uses
another linker, and Wine replaces every system service. The kit in [phase-bench.md](phase-bench.md) measures the real
app on a PC. It has not run yet, so neither phase is accepted by this page.

"Before" is `609ebea`, the code before this round, unless a cell names a phase start: `70aabdfa` for Phase 1 and
`1914c1e5` for Phase 2. The phase column says whose requirement the value belongs to. Each commit of this round
has its numbers and how they were taken in its message (`git log 609ebea..`).

## Results

### Size and build

| Metric | Phase | Before | After | How measured | Still to confirm on Windows |
| --- | --- | ---: | ---: | --- | --- |
| `vayun.exe`, bytes | 1 | `70aabdfa`: 19,021,824 | 10,321,408 | Cross build of each source with its own official options and pages, stripped | Size of `src-tauri\target\release\vayun.exe` after `scripts\build-exe.ps1` |
| `vayun.exe`, bytes | 2 | `1914c1e5`: 19,731,456 | 10,321,408 | The same | The same |
| `vayun-mcp.exe`, bytes | 2 | `1914c1e5`: 18,328,576 | 2,281,472 | The same | Size of `vayun-mcp.exe` from the same build |
| Pages built into the program, bytes | 1, 2 | 399,364 | 323,656 | `du -sb dist` | None, the files are the same |
| Whole installation, bytes | 1 | 513,444,569 | about 39,162,000 | [Record](agent-deps-size.json) of an installed app two days newer than `70aabdfa`, with the same recipe for its Python; sum of the files of today, with the programs of the cross build | `disk_bytes` of the kit |
| Whole installation, bytes | 2 | 46,203,848 | about 39,162,000 | Record of the last Windows package before `1914c1e5`; the same sum | The same |
| Files of the installation | 1, 2 | 33,405 and 17 | 8 | The same records | The same |

**On a PC the two programs got less smaller than the first three rows say.** The linker for Windows leaves out unused
functions by itself, the linker of the cross builds does not. Real Windows builds had these sizes: `vayun.exe` 15,017,472
bytes for `70aabdfa` ([record](../handoff/70aabdfa.json)) and 14,888,960 shortly before `1914c1e5`
([record](surface-07/doctor-native-runtime-07.json)), and there `vayun-mcp.exe` had 2,975,744. The cross builds of today
are 4.6 to 4.7 MB and 0.7 MB below that, not 9 and 16 MB. No Windows build of today has been measured.

Both programs passed the checks of `scripts/windows-artifact.ps1` in PowerShell 7 and started under Wine: the
offline probe of the driver, and the tool lists of the MCP server in its three modes.
The library tests also pass under Wine when they are built with the options of the scripts (2,625 names, 24 of them
ignored, before the last two tests came).
The release loads thirteen system libraries at their first use, and eleven for the screen only in a mode that has one
(`LATER` and `SCREEN` in [build.rs](../../src-tauri/build.rs)). The MCP process answers without them. The app and the driver
load all eleven before anything else and do not start if one is missing, so a stop never waits for a library. Every number
under Wine that has to do with this comes from a build that imitates it (`dlltool --output-delaylib` for the same libraries).
There the workload `driver-pipe` started its driver in 135 and not 203 ms, with 55 and not 76 handles and 33.2 and not 39.6 MB,
against the same build with the nine late libraries of before (median of 5 in turn). `shell32` is loaded early in the
driver all the same: it gets the shell ready at its start.

### The driver and its pictures

| Metric | Phase | Before | After | How measured | Still to confirm on Windows |
| --- | --- | ---: | ---: | --- | --- |
| Drivers started for one Act, Guide, Drive or Background task without a local search or clicking run | 2 | 2 | 1 | `whole_path::counts` with the real driver process | Task Manager during a task |
| Yes to a ready driver and the names of the apps, ms | 2 | 376 and 387 | 11 and 6 | Medians of two runs of 15 under Wine, taken again in the review. The first figures, 844.9 and 14.6, did not come out again. The person takes longer to answer than the driver to start | Time from Allow to the first step |
| Drivers started for four tasks of a connected agent in a row | 2 | 1 | 1 | The same tests | Task Manager during the workload `window` of the kit |
| Driver after the end of a task from the bar | 2 | up to 60 s | ends with it | The same tests | Task Manager after a task |
| Driver after the end of a task of a connected agent | 2 | up to 60 s | up to 10 s, in Private mode and after an error ends with it | Tests of the worker | The same |
| First list of apps, slow shell or none, ms | 2 | 1,000 or 2,500 | 180. A request that names an app in it: then a second list, up to as long as before | Clock of a test | First task after a restart, with a store app open |
| Pictures packed for a task with two inputs, window in front | 1, 2 | 5 | 3 | `whole_path::counts` with the real driver process. As many are taken as before | None |
| The same in a covered window (Background) | 1, 2 | 7 | 3 | The same | None |
| Look at a window with some text right before an input, 1280x720, ms | 2 | 15.9 to 16.2 | 7.1 to 7.4 | Real app code and driver process under Wine, painted pictures, medians of three runs of 41. [All pictures](rust-driver.md#a-look-right-before-an-input) | Time from the yes to the input |
| Bytes of that look in the pipe | 2 | 109,135 | 206 | The same picture | None |
| Reads of the pipe for a picture of 1.3 MB | 2 | 160 | 21 | Counted by a test | `observe_new_ms` of the workload `window` in the kit |
| Graphics devices for 10 pictures, every 2nd one missed | 2 | 5 | 1 | Graphics card that counts, in a test | GPU memory in Task Manager |
| Textures for 10 pictures of one window | 2 | 10 | 1 | The same | The same. It falls 10 s after the last picture |
| Waits of the capture thread for 10 pictures | 2 | 60 | 30 | The same | CPU of the driver |
| Wait after a message to a window, effect after 40 ms, ms | 2 | 500 | 124 | Clock of a test | A click in a covered window |
| The same: effect at 450 ms, none, or a window that never rests, ms | 2 | 500 | 500 | The same | A window with a video |
| Pictures sent in 10 s of a 59.94 Hz screen | 2 | 536 of 599 | 599 of 599 | Clock of a test | The area mode |
| Age of these pictures, mean and largest, ms | 2 | 11.7, 20.5 | 3.4, 3.9 | The same | The area mode |
| Largest list of pixels for a 4K window, bytes | 2 | 24,883,200 | 2,764,800 | From the sizes | Peak memory of the driver |

### Loops over pixels and the local locator

The code of `609ebea` with its options against the code of this round with the options of the Windows scripts, link step
included. One small program for each, called from code at level `z` like the app, under Wine, median of 5 rounds in turn.
The outputs of the picture loops are the same bytes, but for the PNG, which holds the same pixels.

| Metric | Phase | Before | After | How measured | Still to confirm on Windows |
| --- | --- | ---: | ---: | --- | --- |
| Window of 1920x1080 made smaller to 1280x720, ms | 2 | 37.0 | 12.2 | Small program, alternating | `observe_new_ms` of the workload `window` |
| The same from 4K, ms | 2 | 90.1 | 32.0 | Small program, alternating | The same |
| Packing 1280x720 as PNG, ms | 2 | 47.3 | 25.2 | Small program, alternating | The same |
| Bytes of that PNG | 2 | 451,722 | 440,022 | Small program, alternating | None, the bytes are the same |
| 1920x1080 of the screen into the form for a hosted model, ms | 1, 2 | 14.1 | 2.8 | Small program, alternating | None |
| PNG of 1920x1080 read into that form, ms | 1, 2 | 22.3 | 8.9 | Small program, alternating | None |
| Made smaller for a hosted model, 1280x720 to 640x360, ms | 1, 2 | 43.1 | 8.7 | Small program, alternating | Time to the first answer |
| Locator: matrix product of 128 patches, ms | 1, 2 | 661 | 60.2 | Small program, alternating | How long one search takes. It has 240 s |
| Locator: matrix product of 64 words, ms | 1, 2 | 1,581 | 70.1 | Small program, alternating | The same |
| Locator: attention over 1,024 patches, ms | 1, 2 | 3,101 | 1,321 | Small program, alternating | The same |
| Locator: pointer head over 256 patches, ms | 1, 2 | 3,376 | 450 | Small program, alternating | The same |

The review wrote new programs for the largest of these gains and took the median of 9 rounds in turn. All of them hold, and
the three of the locator are smaller there. 128 patches took 495.5 and then 62.7 ms, 64 words 1,349 and 71.9 ms, and the
pointer head, with a hidden layer of 3,072, 3,524 and 584 ms. Making a window smaller took 33.7 and 12.1 ms, from 4K 88.7
and 31.6 ms, and packing another picture of 1280x720 62.7 and 29.4 ms. The results of the loops had the same hash, and the
PNG was smaller than before.

### Voice

Before is `609ebea`. `1914c1e5` had the same way to load and to listen. `70aabdfa` had not: its voice ran in the Python
worker. [A table below](#voice-of-both-starts) compares both starts. Real speech files, a release program under Wine.

| Metric | Phase | Before | After | How measured | Still to confirm on Windows |
| --- | --- | ---: | ---: | --- | --- |
| Bytes read for each start of voice | 1, 2 | 405,404,751 | 226,458,311 | Counters of the Linux kernel, 3 runs | "I/O read bytes" of Vayun in Task Manager |
| Bytes hashed for each start | 1, 2 | 47,328,256 | 23,664,128 | Counted | None |
| Bytes read for each reset of the detector | 1, 2 | 24,316,288 | 0 | The same counters | None |
| CPU of a start, ms | 1, 2 | 4,560 | 2,440 | The same | CPU time in Task Manager |
| CPU for 28.7 s of speech, ms | 1, 2 | 20,490 | 6,730 | Mean of two runs | CPU while you speak |
| Extra threads of the recognizer | 1, 2 | 3 | 0 | Counted | Threads of Vayun |
| Wake-ups a second of a silent connection | 1, 2 | 98 | 1 | Counted on Linux | Context switches of `vayun-voice-wire` |
| A frame waits for its turn to be sent, ms | 1, 2 | 7.7 | 0.03 | Median of 200 on Linux | None |

### Models, stop and rest

| Metric | Phase | Before | After | How measured | Still to confirm on Windows |
| --- | --- | ---: | ---: | --- | --- |
| Connections for two tasks of one conversation | 1, 2 | 2 | 1 | Server in a test, local and hosted | The same TCP port for a follow-up within 50 s |
| Stop to "stopped" while a model thinks, ms | 1, 2 | 18.2 | 1.0 | Median of 31 stops under Wine, without and with the new signal | Stop on the bar |
| Stop to the end of the wait for a realtime task model, ms | 1, 2 | 50.6 (Qwen), 43.2 (Gemini) | 0.1 | The same, with a made-up service that says nothing | Stop on the bar |
| Looks at a waiting request in 4 s, where the hands pause nothing | 1, 2 | 192 | 32 | Counted by a test | None |
| CPU of the first plan in an MCP process, ms | 2 | 8.8 | 1.7 | Release programs under Wine, median of 21 in turn. `1914c1e5`: 1.8 | `cpu_active_ms` of `mcp-drive` in the kit |
| Memory that this plan leaves in use, KB | 2 | 1,876 | 528 | The same. `1914c1e5`: 540 | `private_peak` of `mcp-drive` |
| Buffers for the picture of a request | 1, 2 | 2, or 4 for "Read this window" | 1 | Counting allocator on Linux | Peak memory during a task with pictures |
| Timers a second of the bar's page at rest | 1, 2 | 1.0 | 0 | Trace of headless Chromium | CPU of WebView2 at rest |
| CPU of a personal mascot at rest, % of a core | 1, 2 | 0.96 | 0.26 | Headless Chromium on Linux | The same |
| Async threads of the app | 1, 2 | one per processor | 2 | Small program with the same runtime on Linux | Threads of Vayun |

## What had to be fixed when the parts came together

- **Fast loops and the link step.** The matrix loops of the locator were made fast by compiling `vayun-vision` at level 3.
  Then the programs were linked in one step to make them smaller, and that step works at the level of the app, `z`. The
  loops took three to four times as long again. They now name their vector instructions
  ([table](../../docs/performance.md#size-of-the-windows-programs)).
- **A kept connection and the reader of text.** The reader was let go only in a wait without an end. A connection that waits
  for a follow-up made that wait 55 s long. The reader now goes as soon as nothing runs.
- **A kept connection and a server that hangs up first.** Some model servers close a quiet connection after 5 s. Nothing here
  read that before the follow-up went out, so that request was lost and failed. The connection is now looked at first.
- **A stop while text is read.** The reader can end its wait of up to two seconds early, but only the local search told it
  of a stop. A read in front and in the background, the search under a click, the marks of Guide and the clicking area do
  too now.
- **The credit for ported code.** Two new files of the driver were missing in the list that puts their licence into the
  installation.

These pairs were tested together and needed no change: a driver that is kept and a graphics device that was given back, the
early end of a wait and a picture made smaller while it is read, a waiting connection and a driver that is ready when a
stop or Private mode comes, the bar's stopped clock and an open question.

## What the review found

The round was read once more as a whole, each part by another reader than its writer. Each fault below was first shown by a
failing test or by a count. The commits after `e785d09` say how.

**Safety and correctness**

- **A crash between two steps counted as a good end.** One driver serves a whole task now, so it is idle while the model
  thinks. If it died then, the next task started another one at once, without the 30 seconds that follow a failure. The end
  of a task, of a wait and of a hand-over now ask Windows whether the process still runs.
- **An app chosen from a list that lacked its name.** For "Export from Notes Pro", with Notes running too and the name of the
  second app still on its way, the first question proposed to read Notes. A match now has to be one in the whole list too.
- **An answer with the approved picture itself** counted as a new look before an input in front and before a click on a whole
  screen. It takes a driver with a mistake to give one, and it was so before this round. Every path asks for another
  capture id now.
- **A lost app name.** A question that reached the thread for names just as it ended its pause was answered by nobody. A
  trial lost 18 of 2,500 names, and none after the change.
- **A follow-up on a connection that the server had closed** failed, and the end of a connection waited for a name that Windows
  still looked up.
- **A driver that waited after a task in Private mode.** The wait for the next task of a connected agent, new in this review,
  looked only at the switch of a worker. The two workers of Private mode for a connected agent do not have it on. Their
  driver ends with the task now.

**Speed and resources**

- A stop did not wake a wait for Qwen Omni or Gemini Live. It does now.
- Tasks in a row started one driver each, and the first plan of an MCP process read word lists that it does not use. See
  [below](#what-was-worse-and-what-may-be).
- Pictures that nobody looks at were packed as PNG. The driver now sends a digest of their pixels.

**Building and checking**

- Each `tauri build` rewrote the checked-in `src-tauri/Cargo.toml`, so a second build no longer came from the commit.
- A change of `native/vision` alone did not start the check on a real Windows desktop, no job ran the tests of that crate, and
  a page with a new Tauri command could pass its pull request.
- The guide of the kit stopped at an empty name after the restart that it asks for.

**Numbers that did not hold** are corrected in the tables: the time to a ready driver, the matrix loops of the locator, and the
gain in size on a PC.

## The last steps

What stood open after the review and could be done without a PC is done. The code before these steps is `aec88ba`. They were
read once more by another reader as well.

- **A stop while a connection to a realtime model or voice opens** ends the wait at once. Windows opens the connection on the
  thread that reads it later, and the thread that waits looks at the stop, its limit and the person's hands by itself. With a
  made-up service that answered late or not at all, the wait after a stop took 0.7 to 11.9 s under Wine. Now it takes 0.03 ms
  (median, the longest 6.6 ms). A normal opening takes up to 1 ms more.
- **The MCP process** has two threads and not three, and it and the scripted worker load no library of the screen
  ([numbers](#both-starts-and-today-side-by-side)).
- **A connected agent** gets only the fields that a client reads. The number of a step, how many there are, whether it is a dry
  run and whether a pause can be resumed no longer leave the app, on every system. Older clients answer the same as before.
- **A request to the decision model** asks before each of its steps, and at least every 50 ms, whether the task still allows it.
  Before, a stop or Private mode while its connection opened did not keep the picture for a choice from going out, and the
  request ran to its limit of 8 s. macOS and Linux use the same code, so it holds there as well.
- **The second sentence of the OpenRouter voice** is asked for at once when the first request could not start: after 0.06 ms and
  not 1,000 (median of 9 on Linux).
- **The kit** starts both builds once before the first block of a workload and does not use those times, so the first block
  follows the same runs as every other. Reports have a new format, so both builds need a report of this kit.
- **The Demo** leaves out the commands of Tauri that no page uses: 8,598,528 bytes and not 10,105,344 in a cross build.
  `vayun-mcp.exe` has no pages, and the setting changes nothing there.
- **GitHub** has a job that runs the library's tests on a Mac. A manual run of `tests.yml` also runs the check of the driver on
  a real Windows desktop, so a branch needs no pull request for it.

The second reading found two faults in the new MCP process, and one more on macOS and Linux:

- It stayed behind when its client stopped reading the answers and kept the input open. It ends at once now, as before.
- A stop or a plan could get its answer from a connection that was already gone. The end of a connection now comes before a
  limit that has passed.
- macOS and Linux looked at the clock before the bytes that had come. A pause that is there already now counts before the next
  step of a plan.

## What stays open

None of these lets an input out that was not approved.

- The step that Windows is in when a stop ends the opening of a realtime connection ends by itself: up to 3 s for the name,
  4 s to connect and 8 s for the upgrade. An upgrade on its way can still reach the service, with the key in its header. No word
  or picture of the task goes over it. Until it ends it holds one of the three places for such connections. A TLS handshake has
  no limit of its own: under Wine it ended only when the other side hung up.
- A stop that comes while a realtime connection is stuck in sending waits for the limit of 3 s for sending.
- A request that is written at the very moment the server closes the connection fails. It is not sent again, because nobody
  can tell whether it arrived.
- A caret or an animation in a covered window can end the wait after a click before its effect shows. The next picture is
  then an early one, and a model can take it for no effect and propose the click again.
- A shell that takes longer than 2.5 s for a name leaves the application id. The app is then not proposed by its name.
- The app cannot check that the first digest of a picture belongs to its PNG. Both come from its own driver.
- A click on a whole screen, area mode and the frames for a connected agent still pack and send PNG files.
- If the Roaming folder was moved and an old `mcp.json` is still in the usual place, the MCP process tries its old address
  and token first. If they do not work there, it asks Windows where the folder is.
- Suites of `test_windows.py` that build release programs run in the Windows job of 1,920 MiB. The compiler needs more.
- The late load of the libraries has never been linked by the linker for Windows, which does it in the release. Under Wine a
  build imitates it.
- No changed workflow has run on GitHub yet, and neither has the new job for macOS.
- No step of the [checklist](next/windows-checks.md) has been done on a PC.

## What got larger or slower

- The review added 45,568 bytes to `vayun.exe` and 1,024 to `vayun-mcp.exe`. The last steps added 4,096 to
  `vayun-mcp.exe` and took 4,608 off `vayun.exe`.
- The largest compiler process of the build needs 3,019 MiB. It was 2,623 MiB for `70aabdfa` and 2,711 MiB for `1914c1e5`.
- Photographs as PNG are up to 5.6% larger, and one made-up scene 6.6%. All 16 test pictures together are 0.1% larger.
- A message to a covered window opens one more capture, for two frames and one copy.
- A driver that is connected holds 56 KB more for its answers.
- A read that an input can follow takes 0.2 to 2.0 ms more, for the digest of its pixels. Each look that is only compared
  with it saves 4.5 to 37 ms.
- A request that names a running app asks the driver for the list of apps twice. The second time waits for slow names.
- A graphics device and one texture stay for up to 10 seconds after a picture. Before, the device stayed until the driver
  ended.
- With the link step, loops that name no vector instructions lose 15 to 40%, such as making a picture smaller. They are
  still faster than before this round.

## Tried and not taken

- **Size:** thin LTO (15,073,280 bytes after the first step against 12,485,632, and more processor time), the app at level 2
  or 3 (12,787,712 and 13,041,664 bytes), the app in one unit (163 KB less, but a large JSON message took 3.4 ms to
  write and not 2.2), level `s` for libraries without a hot loop (118 KB less), pages without compression (estimated as a
  tie). Ending the program on a panic was never tried: held keys and buttons are let go in `Drop`.
- **Driver:** taking the check and the picture right before an input away, longer turns while waiting for a reply, fewer looks
  at the mailbox. These are safety checks, or the only way to see a Stop or the person's touch. One message for `begin`
  and `finish` would save 1 to 3 ms a pair and touches the rules of an operation.
- **Pictures:** skipping areas that did not change and fewer checks of the window in area mode, Huffman tables of our own
  for JPEG (window pictures 0.8 to 6.3% smaller).
- **Controls:** one question for all children of a control. A table of 10,000 rows would be fetched for a list that ends at
  1,000.
- **Voice:** hashing both libraries side by side (estimated 40 ms for one more thread), keeping the library loaded after
  voice ends (10 to 15 MB for good), giving memory back to Windows by hand (no effect under Wine).
- **Models:** a kept client without its connection (8 microseconds to make a new one), TLS tickets shared between conversations.
  They would link the conversations at the server.
- **Pages:** hiding the page of the bar or of the marks (nothing to gain at rest, and a question could show later), pages in
  pieces (the bar stood after 194 ms and not 101), Glide without the animations that change nothing (no gain).

## No improvement shown yet

What the owner asked for is every value better than at the start of its phase. None of the values below has a number from
Windows for the code of today. This section says what is known about each of them, what speaks for and against a gain on a
PC, and which workload of the [kit](phase-bench.md) decides it. "First start" is `70aabdfa`, with Python for the agent, voice
and MCP and a C# driver. "Second start" is `1914c1e5`, where only the driver and the capture were C#.

In short:

- **Phase 1** has a wide margin wherever Python took part, which is almost everywhere.
- **Phase 2** has its gain where the C# driver was, in `window`, and in voice. The MCP process and the scripted worker start in
  half the time under Wine, with half the memory and fewer than half the handles. Their work for one step is the same as at its
  start, and so is that of the app at rest. There one run can call them either way.
- **A few values cannot fall in Phase 2**, and the kit does not pass an equal one. They are under
  [For the owner to decide](#for-the-owner-to-decide).

### Both starts and today side by side

Programs of the three sources, built in the same way and started in turn. Wine has no WebView2 and no .NET here, so the
window of the app, the C# driver and real pictures are missing.

**MCP process and worker** under Wine, with the work of the kit. The first start ran 7 times on a busy machine, and its
starts took 1,619 to 5,180 ms. For the other two the starts and cycles are medians of 21 starts and 16 blocks of 40 cycles in
turn (half of them within 5% of the median, in `mcp-decision` within 10%), the other rows of 4 whole runs in turn. The build
of today imitates the late libraries of the release. A Stop takes 0.25 ms in `mcp-drive` and `mcp-handoff` at the second start
and today (median of 1,000 in turn).

| Value | First start | Second start | Today |
| --- | ---: | ---: | ---: |
| Start of `--mcp --tools drive`, ms | 3,429 | 115.5 | 54.0 |
| CPU of that start, ms | 1,374 | 63.9 | 22.1 |
| One cycle of `mcp-drive`, ms | 34.5 | 2.63 | 2.57 |
| CPU of that cycle, ms | not taken alone | 1.38 | 1.34 |
| One cycle of `mcp-handoff`, ms | 7.1 | 0.52 | 0.52 |
| One cycle of `mcp-decision`, ms | 267 | 21.0 | 19.5 |
| One cycle of `worker`, ms | does not run under Wine | 0.79 | 0.78 |
| Start of `worker`, ms | does not run under Wine | 121.2 | 56.1 |
| CPU of the paced work in `mcp-drive` and `mcp-decision`, ms | 1,431 and 2,256 | 83.3 and 241 | 78.6 and 227 |
| Private memory after the work of `mcp-drive`, bytes | 101,380,096 | 27,371,520 | 13,754,368 |
| Processes, threads, handles at rest | 3, 5, 125 | 1, 3, 33 | 1, 2, 14 |
| The same of `worker` | does not run under Wine | 1, 2, 31 | 1, 2, 11 |
| Read and written in a run of `mcp-drive`, bytes | 62,972,454 and 14,900,754 | 19,818,642 and 1,030,533 | 11,465,087 and 920,298 |
| Messages to the app in it, and their bytes both ways | 633 and 167,323 | 633 and 167,323 | 633 and 167,323 |

**Do not expect the memory and the bytes read to fall like this from the second start to today on a PC.** Wine copies the
whole program into private memory and reads it for that. Windows maps it. The program is 9.5 MB smaller in these builds, which
is about half of the gain in memory. The other half, 6.7 MB, are libraries that the MCP process and the scripted worker no longer
load. Windows shares the code of a library between processes, so less than that is private there. The handles that are gone
are those that these libraries opened. Windows has its own numbers for both.

**`vayun-mcp.exe`**, which the installer brings for clients, in the same way (single runs of `mcp-drive` at rest) had 31 handles,
3 threads and 27.2 MB at the second start. `aec88ba` has 23, 3 and 7.5, and today it is 14, 2 and 5.1. A client that names no
folder of its own gets the same: the server finds the app in the usual folder, and asks the shell of Windows only if nothing
answers there.

**The app at rest**, as a Linux build with WebKitGTK on a virtual display. It is a stand-in for what all systems share: it has
no worker, no driver, and the async threads of Windows are not in it. Median of 13 runs in turn. The memory of single runs
differs by up to 1.5 MB for the core and 2.9 MB for the pages, in the same way for all three.

| Value | First start | Second start | Today |
| --- | ---: | ---: | ---: |
| Start until its MCP endpoint answers, ms | 195 | 145 | 146 |
| Private memory of the core, KB | 23,360 | 23,636 | 23,480 |
| Private memory of the pages, KB | 69,260 | 69,312 | 69,596 |
| Threads of the core | 20 | 20 | 20 |
| Wake-ups of the core a second | 20 | 20 | 20 |
| Script of the bar's page, bytes | 124,555 | 131,683 | 134,682 |
| Its heap in headless Chromium, KB | 1,366 | 1,374 | 1,376 |
| Its timers a second at rest, in Chromium | 1 | 1 | 0 |

<a id="voice-of-both-starts"></a>
**Voice**: load the detector and the recognizer, then hear 15 s of speech three times. Real speech files under Wine, median of
5 runs in turn. The first start is its own Python files with sherpa-onnx 1.13.8 and numpy 1.26.4, without the rest of the Python
worker.

| Value | First start | Second start | Today |
| --- | ---: | ---: | ---: |
| Load, ms | 4,903 | 4,372 | 2,324 |
| CPU for the 15 s, ms | 9,420 | 9,440 | 3,470 |
| Time for the 15 s, ms (2,466 to 6,120 in single runs) | 4,198 | 3,387 | 3,474 |
| Largest private memory, MB | 427.5 | 345.8 | 339.4 |
| Private memory while it listens, MB | 422.4 | 340.2 | 336.2 |
| Private memory after its end, MB | 317.2 | 202.3 | 203.9 |
| Threads | 16 | 13 | 10 |
| Bytes read, MB | 418.8 | 409.5 | 230.5 |

**Older records from a PC with Windows** show what the first two columns mean there. They are from other builds and other runs,
so they are no comparison with today. The MCP process of `70aabdfa` took 1,013 ms to start and held 3 processes, 14 threads,
437 handles and 52.3 MB ([record](../handoff/70aabdfa.json)). A Rust build made after it took 73.5 ms and held 1 process,
7 threads, 161 handles and 2.5 MB ([record](../handoff/compact.json)). A Rust worker with the C# driver held 5 processes,
49 threads, about 1,020 handles and 57 to 60 MB ([record](../native-agent/rust.json)). Today the same work has two
processes, with 8 threads in all under Wine.

**Long runs** show no leak. One driver served 150 tasks of a connected agent, each with a picture. Its private memory went from
89,984 to 90,436 KB, and that of the app and its worker from 93,684 to 93,768 KB (test build under Wine). In the first table the
memory of the MCP process does not grow after its first plan, for 680 cycles of each workload.

### Value by value

| Value | Phase 1 | Phase 2 | What decides it |
| --- | --- | --- | --- |
| Start, cold and warm | Better: no Python to start. Under Wine 15 to 30 times as fast. | MCP and worker in less than half the time under Wine, partly because Wine reads the program. For a gain on a PC: a smaller file and 13 modules where there were 40. Against: the app itself starts no faster on Linux. | `start_cold_ms`, `start_warm_ms` of every workload |
| First answer | Better for MCP and the worker. | Open. The app answers in the same way as at both starts, so expect about the same. | `client_start_ms` of `desktop-demo` and `window` |
| Observation | Better around the picture: the worker answered in 0.16 and not 16 ms in the old records. | Around the picture equal. The picture itself is open. For: one process in place of two, faster loops, and a driver that starts while the first question is open. Against: nobody has timed the C# side. | `first_observe_ms`, `observe_new_ms`, `observe_ms` of `window` |
| Age of a picture | As Phase 2. | Open, as Wine has no compositor. For: fewer waits, one graphics device. | `picture_age_ms`, `stale_frames` of `window` |
| Question on the screen | Better: no Python between the worker and the page. | Likely equal: the same path. A driver starts only after the question went out. | `shown_ms` of `question`, `approval_ms` of `desktop-demo` and `worker` |
| Stop | Better: 3.9 against 0.15 ms in `mcp-handoff`. | MCP equal within the noise (0.28 and 0.26 ms in `mcp-drive`). Faster while a model thinks or a realtime connection opens, which the kit does not see. | `stop_ms`, `cancel_ms` of every workload |
| Throughput | Better: 14 times as many cycles in `mcp-drive`. | Equal within 2%. Nothing in this round aims at it. | `work_per_s` of `window`. The MCP workloads can fall on either side |
| CPU | Better. | A start of MCP or the worker costs 65% less under Wine, the paced work with plans 6% less, other cycles the same. At rest the bar has no timer. | `cpu_start_ms`, `cpu_active_ms`, `cpu_total_ms` of every workload |
| Memory, steady | Better: no Python worker (25.8 MB in the old records). | MCP and worker half under Wine, and less by the libraries of the screen on a PC. The app equal. For, with a driver: one small process and not the C# driver with its helpers. | `private_idle`, `ws_idle` of `desktop-demo` and `window` |
| Memory, peak | Better. Voice 21% less. | As above. Voice 2% less under Wine, too little to promise. | `private_peak`, `ws_peak` of `window`. Voice by hand |
| Memory after a stop | Better. | A driver waits up to 10 s after a task of a connected agent, and the kit looks after 2 s. For: it is one process, and the C# driver stayed for a minute. After voice 1% more, within the noise. | `private_stopped`, `gpu_memory_stopped` of `window` |
| GPU | As Phase 2. | Open. For: one device for all pictures, given back after 10 s. Against: the C# capture used the graphics card as well. | `gpu_*` of `window`. The others are 0 and pass |
| Handles | Better. | Better: 14 and not 33 for MCP, 11 and not 31 for the worker, both under Wine. Better with a driver. | `handles_*` of every workload |
| Threads | Better. | MCP has 2 instead of 3. The worker is equal, with 2. The app has two async threads and not one for each processor. | `threads_*` of `desktop-demo` and `window` |
| Processes | Better: one or two less for each MCP client and worker. | One driver process where the old record has four beside the worker. The app at rest has the same number. | `processes_*` of `window` |
| Disk space | Better: 513 against about 39 MB. | Better: 46.2 against about 39 MB. | `disk_bytes` |
| Disk traffic | Better: no Python files to read. | Better for voice. Elsewhere most of the gain under Wine is the copy of the program. | `io_read`, `io_write` of every workload. Voice by hand |
| Network | Requests and bytes of MCP are the same. | The same. | `net_requests`, `net_bytes` of every workload |
| Text recognition | As Phase 2. | Open, as Wine has no recognizer. For: one wait for Windows for each picture and not four. | By hand: read a window that has no list of controls |
| GPU of the mascot | Less for a personal picture. | The same. Glide still draws all the time. | Task Manager with the mascot on and off |

The kit runs `driver-pipe` for Phase 2 only. There it compares the C# driver with today's: start, transactions, handles, threads
and memory. Today's driver under Wine gave 135 ms, 1.1 ms, 55, 8 and 33.2 MB, together with the process that asks it.
About half of that memory is copies of the program.

### What was worse, and what may be

- **The first plan of an MCP process** was worse than at the second start: 7 ms more CPU and 1.3 MB more memory for good.
  On a PC, where this process held 2.5 MB, that would most likely have failed Phase 2. Fixed: it is a little better than
  at that start now.
- **Tasks in a row.** This round first ended the driver with every task. Four tasks in a row from an agent then started four
  drivers, and one at the second start. Fixed: it is one again.
- **The page of the bar** loads 2% more script than at the second start and 8% more than at the first, for the text of new
  features. In Chromium its heap is 0.1% and 0.7% larger. The time until it stands shows no difference beyond the noise.
- **Bytes of a picture** in `window`. Both starts let Windows pack the PNG. Today Vayun does it, to be faster. Which one is
  smaller for the window of the kit is not known. If `net_bytes` or `io_write` of `window` are worse, look there first.
- **Bytes written in `mcp-decision`** are 3% more than at the second start under Wine (3,583,298 and 3,467,285). All of the
  difference goes to Wine's own server. The program writes the same 3,021 bytes in a cycle.

## For the owner to decide

- **Values that cannot fall in Phase 2.** The kit calls an equal value "no gain", and a person has to decide: either these values
  pass when they are equal, or somebody pays the price below.
  - **Messages** (`net_requests`): 137 in `mcp-handoff`, 633 in `mcp-drive` and 1,937 in `mcp-decision`, at both starts and
    today. Each is a request of the client or one step of a plan that the app checks by itself. Fewer would need a new protocol
    in which one message stands for several approved steps, beside the one of today for older apps.
  - **Their bytes** (`net_bytes`): 14,857, 167,323 and 1,053,925. There are no spaces and no fields that the app ignores. The app
    takes only ids of 32 characters for forms, plans, decisions and pictures. The id of a single step could be shorter. That
    saves 2 to 3.5% in `mcp-drive`, and two clients could then pick the same one.
  - **Processes**: one for MCP, the worker and the app at rest, beside those of WebView2.
  - **Threads of the worker**: one reads the commands, one does the work. With a single thread a Stop would wait for the end of
    what it should stop. The two of the MCP process are there for the same reason: one for the client, one for the app and for
    the end of a wait that lasts too long.
  - **Time and CPU of one step**: 0 to 7% below the second start. What is left is mostly the pipe, the socket and Windows waking
    the other side, with one read and one write for each message.
- **Glide at rest** draws all the time. A still picture at rest would end that, and it changes how the mascot looks.
- **PNG.** Pictures pack about twice as fast. The limit for this round was 3% more bytes on the test pictures. Their sum keeps
  it, single photographs do not. The change can be taken out alone: revert `e4c3379` and settle
  the list of modules in `native/vision/src/lib.rs` by hand.
- **The app at level 3** would give those loops back their full speed for about 2.8 MB more in `vayun.exe`.
