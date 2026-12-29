# What round 23 made faster and smaller

29 December 2026. **No number on this page is from real Windows.** They come from a Linux container: cross builds for
`x86_64-pc-windows-gnu`, tests under Wine 9, counters in tests, and small programs around the real code. The release uses
another linker, and Wine replaces every system service. The kit in [phase-bench.md](phase-bench.md) measures the real
app on a PC. It has not run yet, so neither phase is accepted by this page.

"Before" is `609ebea`, the code before this round, unless a cell names a phase start: `70aabdfa` for Phase 1 and
`1914c1e5` for Phase 2. The phase column says whose requirement the value belongs to. Each commit of this round
has its numbers and how they were taken in its message (`git log 609ebea..`).

## Results

### Size and build

| Metric | Phase | Before | After | How measured | Still to confirm on Windows |
| --- | --- | ---: | ---: | --- | --- |
| `vayun.exe`, bytes | 1 | `70aabdfa`: 19,021,824 | 10,280,448 | Cross build of each source with its own official options and pages, stripped | Size of `src-tauri\target\release\vayun.exe` after `scripts\build-exe.ps1` |
| `vayun.exe`, bytes | 2 | `1914c1e5`: 19,731,456 | 10,280,448 | The same | The same |
| `vayun-mcp.exe`, bytes | 2 | `1914c1e5`: 18,328,576 | 2,276,352 | The same | Size of `vayun-mcp.exe` from the same build |
| Pages built into the program, bytes | 1, 2 | 399,364 | 323,656 | `du -sb dist` | None, the files are the same |

Both programs passed the checks of `scripts/windows-artifact.ps1` in PowerShell 7 and started under Wine: the
offline probe of the driver, and the tool lists of the MCP server in its three modes.
The library tests also pass under Wine when they are built with the options of the scripts (2,569 names, 24 of them
ignored).
The release loads nine system libraries at their first use. A build that imitates this (`dlltool --output-delaylib` for the same
nine) had 32 modules in a driver that had answered, and 43 without it. Start, three empty reads and end took 191 and not
213 ms (median of 15 in turn). `shell32` is loaded early all the same: the driver gets the shell ready at its start.

### The driver and its pictures

| Metric | Phase | Before | After | How measured | Still to confirm on Windows |
| --- | --- | ---: | ---: | --- | --- |
| Drivers started for one Act, Guide, Drive or Background task without a local search or clicking run | 2 | 2 | 1 | `whole_path::counts` with the real driver process | Task Manager during a task |
| Yes to a ready driver and the names of the apps, ms | 2 | 376 and 387 | 11 and 6 | Medians of two runs of 15 under Wine, taken again in the review. The first figures, 844.9 and 14.6, did not come out again. The person takes longer to answer than the driver to start | Time from Allow to the first step |
| Driver after the end of a task | 2 | up to 60 s | ends with it | The same tests | Task Manager after a task |
| First list of apps, slow shell or none, ms | 2 | 1,000 or 2,500 | 180. A request that names an app in it: then a second list, up to as long as before | Clock of a test | First task after a restart, with a store app open |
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

The same for both phases: voice ran in Rust in both. Real speech files, a release program under Wine.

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

## What got larger or slower

- The largest compiler process of the build needs 3,024 MiB. It was 2,623 MiB for `70aabdfa` and 2,711 MiB for `1914c1e5`.
- Photographs as PNG are up to 5.6% larger, and one made-up scene 6.6%. All 16 test pictures together are 0.1% larger.
- A message to a covered window opens one more capture, for two frames and one copy.
- A driver that is connected holds 56 KB more for its answers.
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
- **Pictures:** a digest in place of a picture (a frame from before an input must never be used), skipping areas that did not
  change and fewer checks of the window in area mode, Huffman tables of our own for JPEG (window pictures 0.8 to 6.3%
  smaller).
- **Controls:** one question for all children of a control. A table of 10,000 rows would be fetched for a list that ends at
  1,000.
- **Voice:** hashing both libraries side by side (estimated 40 ms for one more thread), keeping the library loaded after
  voice ends (10 to 15 MB for good), giving memory back to Windows by hand (no effect under Wine).
- **Models:** a kept client without its connection (8 microseconds to make a new one), TLS tickets shared between conversations.
  They would link the conversations at the server.
- **Pages:** hiding the page of the bar or of the marks (nothing to gain at rest, and a question could show later), pages in
  pieces (the bar stood after 194 ms and not 101), Glide without the animations that change nothing (no gain).

## No improvement shown yet

These values of the phase comparison have no measurement that shows a gain. Some have a reason to be better, and none has
a number.

- **Start** of the app, cold and warm, and its first answer. The program is smaller and loads nine system libraries later.
- **Memory** of the app and of WebView2: steady, at its peak, after a stop and over many cycles.
- **CPU, GPU, handles, threads and processes** of the whole app, idle and at work.
- **GPU of the hidden mascot.** Its page now rests. Glide takes about 20% of a core with software drawing on Linux, and
  what is saved on Windows is open.
- **Observation** and **age of a picture** in a real window, and how long a **question** takes to be on the screen.
- **Throughput** of the MCP process and **other waits** of it. Nothing in this round changed them on purpose.
- **Text recognition.** One wait for Windows for each picture instead of four, but Wine has no recognizer.
- **Disk space** of the whole installation against `70aabdfa`, which also has a Python runtime and a C# driver.
- **Peak memory of voice.**

## For the owner to decide

- **Glide at rest** draws all the time. A still picture at rest would end that, and it changes how the mascot looks.
- **PNG.** Pictures pack about twice as fast. The limit for this round was 3% more bytes on the test pictures. Their sum keeps
  it, single photographs do not. The change can be taken out alone: revert `e4c3379` and settle
  the list of modules in `native/vision/src/lib.rs` by hand.
- **The app at level 3** would give those loops back their full speed for about 2.8 MB more in `vayun.exe`.
