# Making every metric better than its reference

Done in round 23, see [the record](../optimize-23.md). This is the plan as it was before. No number from a real PC is
there yet. What a person has to do on one is in [windows-checks.md](windows-checks.md), not in part 3 below.

Every work package was taken up. These parts of them were not taken ([the reasons](../optimize-23.md#tried-and-not-taken)):

- **WP8, step (c)**, "8b" below: Huffman tables of our own for JPEG.
- **WP10, step (1)**: only the page of the mascot hides with its window. The pages of the bar and the marks stay awake.
- **WP10, step (2)**: Glide still moves at rest. That is [for the owner to decide](../optimize-23.md#for-the-owner-to-decide).
- **WP13**: the kit does not measure voice, a person does ([by hand](../phase-bench.md#5-voice-by-hand)). Its list of values
  that may stay equal has only those that are at their least, such as one process. The owner decides on the others.

The others are in. WP5 is option A. WP6, step 6 picks the filter for each row and not always Up, which made some files larger.
WP14 was already done in [round 22](../migration-22.md): both libraries are out of the package.

Read on 2026-12-28: branch 025a440, worktrees driver 6f5bc03, driver-capture cd30385, driver-input 3492752, driver-directed e0c3906, images 7a52a06,
voice-side 8ac3812, bench d6f07fc, reference source 70aabdfa, C# driver a42ba92 (the computer-use checkout).

Terms. **P1**: Rust worker + C# driver against Python worker + C# driver. **P2**: Rust worker + Rust driver against Rust worker + C# driver.
Source of a number: **[me]** measured for this plan, **[reader]** measured on this Linux machine by the three readers, **[record]** the project's own qa files,
**[reasoned]** read from the code. No number from this machine is a Windows value: 4 shared cores, load 12-30.
Paths without a root are below `src-tauri/src/`. `driver-*` files are in `<worktree>/src-tauri/src/`.

## 0. What the lead must know first

1. **Three points make an end build slower than its reference by design.** (a) P2: a directed click, scroll or drag is followed by up to 500 ms + one
   compositor flush of waiting that C# does not have (decision P5). (b) P2: the first app list may wait up to 2.5 s for names, C# waits at most 180 ms.
   (c) P1: the first question to a model waits for one driver start, the first read for a second one; the reference had its driver ready.
2. **One gate has no measurement and a bad estimate:** the size of the release exe. Reference 15,017,472 bytes, last measured 14,888,960 (package 07) [record].
   Estimate for 025a440 from line counts: 16.5-18.5 MB [reader, a guess]. Measure this before all other work.
3. **P2 rows without a driver compare the same code with itself** (app start, idle, WebView, plain chat). `judge` in the kit passes a timed row only if
   the bad end of the interval is <= 0, so an equal row comes out "inconclusive" and blocks. Either shared improvements land after the P2 reference is
   frozen, or the owner names these rows as "same code, cannot differ". Do not hold back finished fixes to win those rows.
4. **The kit runs under a hard CPU cap of 10%** (`native/guard/src/main.rs:39-41`). Windows stops the whole job when its share is used, so times jump by
   about 0.6 s (close times in qa/cloud-default: 605, 1782, 2375, 3570 ms, all near multiples of 594 [record]). My inference, not proven. It makes time
   rows depend on CPU use and widens every interval.

## 1. Metrics: where the end build could still be worse

| Metric | Phase | Point that could be worse | What prevents it |
|---|---|---|---|
| Startup | P1 | A new exe takes 2.97 s at its very first launch, Python 0.84 s [record]. Warm starts are better. | Separate row, only on the owner's PC (part 3). WP1 (a smaller file) may help. |
| | P2 | App start is the same code. Driver start: the driver is the whole app exe with its imports; C# is a small exe but loads .NET. | WP2 (ready early), WP11 (delay load) |
| First answer | P1 | `native_agent/session.rs:1681-1692` lists apps before the first request, through a driver started for that alone (`desktop.rs:222`, `driver.rs:624-645`). The reference lists too, but with a connected driver. One start: 396 ms, 453 ms CPU under the cap [record]. | WP2 |
| | P2 | `driver-capture desktop_driver/directory/names.rs:28-36`: names may take 1 s (query) or 2.5 s (list). C# `NativeWindowApplication.cs:104`: 180 ms. | WP3 |
| Observation | P1 | Second driver start at the first read (`desktop.rs:741-755`), again after 60 s idle or a cancelled task, and a refusal for 30 s after a cancel. Same limits in C#, but there one start less. | WP2 |
| | P2 | Settle after directed input (WP5). `driver-capture resample.rs` is compiled for size ("z"). A new D3D11 device after every error, also after NO_FRAME and CHANGED (`capture/worker.rs serve`). A new staging texture per picture. PNG `Balanced`. | WP4, WP5, WP6 |
| Frame age | P2 | The picture is taken, then scaled, packed, sent. Scaling and PNG on 1080p: 22-57 + 68 ms on the busy machine [me]. All of it adds to the age at the time the model or the check sees it. | WP4, WP6 |
| Approval display | both | The question passes the same page. A bar hidden with `hide()` stays visible to WebView2, so it does not wake late today; WP10 must not change that. No row in the kit ("only its arrival at the MCP client is timed"). | WP10 rule, WP13 row |
| Stop latency | P1 | Model request: poll every 40 ms (`planner.rs:869-882`). Driver exchange: poll 15 ms, then up to 900 ms grace. OCR: no stop check for up to 2 s (`ocr.rs`). | WP8, WP12. Keep the 900 ms. |
| | P2 | No stop check inside PNG packing (68 ms [me], 113-132 ms on mixed pictures [reader]). C# also has none, but it packs in a second process. On the capture branch a wait ends only at the 16 ms tick; the fix is c4310fc on driver-input. | WP6 |
| Throughput | P2 | Directed steps: +500 ms each (P5). Typing and foreground drags get faster: C# waits round up to about 15.6 ms, ours are 10-12 ms [reasoned]. | WP5 |
| CPU time | P1 | Two driver starts per task. 1,082,540 bytes hashed at each one. Speech files hashed twice per voice start (47.3 MB). Voice wires wake up to 100 times a second in silence. Once in the records four warm requests used more CPU: 937.5 against 796.9 ms. | WP2, WP7, WP9 |
| | P2 | Scaling at "z": 2-3 times the time of level 3. PNG: `Balanced` 2-4 times the time of level 3 + Up on mixed pictures. | WP4, WP6 |
| RAM steady | P1 | Better by record (257 to 149 MiB private). Tokio starts one worker per logical CPU in each multi-thread runtime. | WP10 |
| | P2 | Kept D3D device and buffers in the driver would raise the steady value. The exe in the driver process is bigger than the C# exe; pages are shared only if they are the same file. | WP6 rule (free after idle), WP11 |
| RAM peak | P2 | Full-window RGB copy in `capture/win32.rs grab()` before scaling: 25 MB at 4K. Reply held 2-3 times (2-3 MB). | WP6 (scale from the mapped rows) |
| RAM after stop | both | A prewarmed driver, a shared speech library or a kept HTTP client must end, or this row gets worse. | End rules in WP2, WP7, WP8 |
| GPU | both | Glass, mascot and page are the same in P1, so a tie. The mascot animates for ever: 0.76-0.86% of one core and 92 thread switches a second against 0.09% and 13 for a still picture [reader, headless Chromium]. | WP10, needs the owner's consent (look changes) |
| Handles, threads | P1 | Better by record (1147 to 1026 handles, driver path). Voice wires and runtimes add threads. | WP9, WP10 |
| | P2 | One process instead of driver + capture process + names process. Our driver adds threads: observer, parent, names, capture worker. Must be counted against 47 threads / 1,016 handles [record]. | WP13 row, WP3 (names thread ends when idle) |
| Process count | P1 | One less by record (6 to 5 in the driver path). In pure chat it can only be equal if no worker process existed; name that row. | Named exception |
| | P2 | Fewer: no capture process, no names process. | - |
| Disk space | P1 | 512 to about 46 MB in total. The exe alone can fail (point 0.2). `vayun_vision.dll` (243,712 bytes) is shipped and never loaded. | WP1, WP14 |
| | P2 | Removing C# frees 1,113,260 bytes; the new driver costs an estimated 0.9-2.1 MB [reader]. Can end larger. | WP1, WP14 |
| Disk I/O | P1 | Hash passes: 1,082,540 bytes per driver start, 23,664,128 per speech library opened, two per voice start. Reads from the file cache cost CPU, cold ones disk. | WP2, WP7 |
| | P2 | The C# hash goes away. The exe is not hashed. | - |
| Network requests | P1 | No request may start earlier than consent. A new TLS connection per task (`planner.rs:319`, 346-367). Whether the reference keeps its connection is **not verified** (openjiuwen core is not on this disk). | WP8 |
| Network bytes | P1 | Chat pictures: the reference packs with `optimize=True` (`screenshot_budget.py`), WIC has no such option that the code sets. Without it Pillow's files grow by 10-22% at quality 85 and 12-36% at 65 [me, 6 pictures of the repository]. Only pictures over 768 KB per request or after a 413. Realtime pictures: the reference does not optimise either. The reference also resends older pictures, the end build only the newest, so whole requests should be smaller [reasoned]. | WP8b, measured on Windows |
| | P2 | A PNG that is sent as it is: size of our RGB PNG against GDI+ with alpha. Ours is probably smaller [reasoned]. A faster PNG level must not lose this. | WP6 limit |

## 2. Ranked work packages

Each one touches its own files. "After" names a branch with unfinished work in the same files. All cargo calls go through
one queue; Wine tests through `bin/check WORKTREE FILTER` (with `FAST=1`). A first build takes longer than a minute; the measurement itself does not.

### WP1 Size of the exe (blocks both phases)
- **Files:** `src-tauri/native-release.toml`; the memory limit in the build job.
- **Change:** first measure 025a440 as it is. If it is over 15,017,472 bytes: `[profile.release] lto = "fat"` (or `"thin"`), `codegen-units = 1`, keep `panic = "unwind"`
  (catch_unwind and the release of held input in Drop need it). The same file must build the P2 reference.
- **Gain:** probe with small crates: thin LTO -4%, one unit -20%, fat LTO + one unit -34% [reader, Linux]. Expect less in the app.
- **Risk:** a build with one unit hit the 2,048 MiB limit and failed (`docs/performance.md:411-414`). This job needs a higher limit: the owner decides.
  LTO can also undo the split between "z" and level 3 by inlining: measure WP4 again afterwards.
- **Test:** the release suite with the same `--config`, above all `desktop_driver` panic and release tests.
- **Here, before and after:** `spec/opt/siz` with both profiles, `stat -c %s`. The real exe: only with the lead's leave (a whole build) or on the owner's PC.

### WP2 One driver per task, ready before it is needed (P1 first answer, first observation, CPU, disk I/O)
- **Files:** `native_agent/desktop.rs`, `native_agent/desktop/driver.rs`, `native_agent/session.rs` (the call at 1681-1692), `native_agent/desktop/input_monitor.rs`. After images.
- **Decision for the lead:** a driver process starts before consent, as in the reference, where it was connected from the start of the app. It only says `hello`.
- **Change:** when the bar takes a task, start a driver on a worker thread up to `hello`, in a separate `spare` slot. After the person's consent the list runs over
  this connection, and the first read takes it over. `running_apps::picker::decode` needs the raw line, so `read_loop` must hand it over for this one request.
- **Safety kept:** `hello` only: no list, no window, no title before consent. The tests "nothing is listed before the model is approved" and `!has_driver()`
  (`session/hosted/tests.rs` about 441-470) stay as they are, which is why the spare is not in `driver`. Drop it on No, on Stop, at the end of the task and after 60 s.
  Hash check and parent check stay at each start.
- **Trap:** the 30 s rule (`open_driver`, `last_start`). A spare that was never used, or was ended by the person's No, must not count, else the next task is refused
  for 30 s. A crash and a failed write must count as today. `idle_retirement_preserves_window_numbers_and_launch_cooldown` stays.
- **Gain:** one start less per task (396 ms and 453 ms CPU under the cap [record], 1,082,540 bytes of hashing) and the other start moves out of the person's wait.
- **Risk:** more RAM while the question is open. Stop, close and "after stop" rows must show no process.
- **Here:** new test with the fake driver that counts starts and the order of lines: before 2 starts, after 1; list line only after consent. `bin/check <wt> native_agent::desktop`.

### WP3 Names must not hold the first list (P2 first answer)
- **Files:** `driver-capture desktop_driver/directory/names.rs`, `directory/mod.rs` (`running`), `directory/win32.rs` (`label`).
- **Change:** at `hello`, let the names thread open the shell's apps folder once, without any window's id, so that the cold start of the shell is paid early. Look up in the order
  of the windows. For the list before a task use a budget of 180 ms as in C# (a field in the query, fixture first); keep 2.5 s for the picker in Settings, whose names are saved.
  End the thread when idle.
- **Safety kept:** a missing name gives the application id. That can only lead to a refusal, never to another app (P3).
- **Gain:** bounds the wait at 180 ms instead of up to 2.5 s. How long the shell really takes is unknown.
- **Risk:** a missing name means the app named in the request is not looked at first; the model then asks in the normal way. C# has the same limit and also only 16 names.
- **Here:** existing tests with the fake `System` and a slow `label`: a list with a 1 s label must answer in < 250 ms, and the next query has the name. `bin/check <wt> directory`.

### WP4 Pixel loops at level 3 (P2 observation, frame age, CPU)
- **Files:** new module in `native/vision/src/`; callers `driver-capture resample.rs` (used by `capture/image.rs` and `locator/preprocess.rs`; on
  025a440 the same filter still stands in `native_agent/locator/preprocess.rs`), `picture/{scale,pixels}.rs`, `native_agent/locator/math.rs`. After the merge of driver-capture; after images for `picture/`.
- **Change:** move the loops into `vayun-vision`, which is not in the size list and is already linked. Then the vertical pass row by row with a flat weight table. Same integers, same rounding.
- **Gain:** 1080p to 720p, median: level 3 22 ms, "s" 47 ms, "z" 57 ms [me, load 16-30; best runs 16, 40, 37]. 4K: 27-28 against 79-82 ms [reader]. Row by row: 10-25% more [reader].
- **Risk:** none for behaviour if the bytes are equal. Costs some KB of exe (WP1).
- **Test:** the present comparison with Pillow values, plus "old and new give the same bytes" for odd sizes and enlargement.
- **Here:** `spec/opt/pix-3` and `spec/opt/pix-z` (4 s each, ready to run); `spec/opt/pixbench` also asserts equal bytes.

### WP5 Settle time after directed input (P2 throughput, observation) - needs a decision
- **Files:** `driver-directed desktop_driver/request.rs` (SETTLE, line 176), `directed/pair.rs` (510, 527, 549, 707, 953, 958). After driver-directed.
- **Today:** each accepted directed press or wheel starts the 500 ms clock, and `native_agent/desktop/driver/directed.rs` (about 708-722) takes the picture at once afterwards. C# starts the clock
  for SendInput, UI Automation and some keyboard paths, not for directed messages. So each directed step is up to 500 ms + one flush slower than its reference.
- **Why it is there:** without it a picture can say "No visible change" too early (`spec/p2-capture.md:114, 450`). It is a correctness wait.
- **Option A (recommended):** the capture session is open during the wait and watches frames. End the wait when a frame differs from the last picture and then no new one
  came for a short quiet time (for example 80 ms). The cap of 500 ms stays, so nothing is reported earlier than today when nothing changes.
- **Option B:** keep P5 and have the owner name it as an exception. **Not an option:** drop the wait without a replacement.
- **Even with A** a click that changes nothing still waits 500 ms, where C# waits 0. That row stays worse and must be named.
- **Risk:** an animation that starts late. The exact picture comparison before the next input stays and refuses if the window moved on.
- **Here:** the fake clock tests: frame changes at 40 ms, at 450 ms, never, always. Expected waits 120, 500, 500, 500 ms.

### WP6 Picture pipeline (P2 observation, frame age, peak RAM, CPU, stop)
- **Files:** `driver-capture desktop_driver/capture/{mod,worker,win32,image}.rs`; merge c4310fc (driver-input `request.rs`) first. Step 5 also `wire.rs`, `native_agent/desktop.rs` (`write`) and `desktop/driver.rs`, so it comes after WP2.
- **Steps, each one commit:**
  1. `worker.rs serve()`: drop the device only for a lost device, not for NO_FRAME or CHANGED.
  2. Open item, pool and session during the settle wait instead of after it. **All window, display and lock checks stay after the wait**, and only a frame that arrived after the wait counts.
  3. Wake on `FrameArrived` (`graphics.rs` has `Events`; the stream uses it) instead of the 5 ms poll. Keep the time limit.
  4. Scale from the mapped rows instead of a full RGB copy (4K: 25 MB peak, 17-18 ms [reader]). Keep the staging texture between pictures of the same size. Free texture, device and buffers after some idle seconds.
  5. Check before input: the driver sends a hash of the scaled pixels, size and place with each picture. The check asks for a capture without PNG and compares the hash. Same strictness: every pixel, same size, same rectangle.
     The C# driver keeps the old way. Saves PNG packing twice per step (68 ms [me]) and its transfer. A safety path: its own review.
  6. PNG: level 3 with filter Up instead of `Balanced`: flat picture 8.3 against 16.2 ms, 140 against 137 KB; mixed 27-44 against 113-132 ms, 494 against 509 KB [reader]. Only if the bytes stay below GDI+ (part 3). Ask for the stop between blocks of rows.
- **Risk:** step 2 could show a frame from before the click if the order is wrong: test with a fake source that has an old frame waiting.
- **Here:** `spec/opt/pixbench` for steps 4 and 6; fake source tests with a counter of devices, textures and PNGs per 10 pictures, for steps 1, 4 and 5. Windows Graphics Capture does not run under Wine.

### WP7 Speech files checked once per conversation (P1 voice start, CPU, disk I/O)
- **Files:** `native/speech/src/{loader,sherpa,detector}.rs`. After voice-side.
- **Today:** `Vad::new` and `Spotter::new` each open a `Library`, which hashes 23,664,128 bytes in 16 KiB steps. Two per voice start. If `reset` makes a new detector, as r2-voice.md section 8 says, one more each time, on the talking thread.
- **Change:** one shared `Library` per conversation with the files held open against writing; a larger read buffer; reset inside the library if the pinned DLL has the call. Release it when voice goes off.
- **Safety kept:** the hash is checked before each load, no cache by time or size. Release order: users first, ONNX last.
- **Gain:** 23.7 MB of reading and hashing per start, the same per reset.
- **Here:** a test hook that counts the bytes hashed per open: 47,328,256 before, 23,664,128 after. The time of SHA-256 over 24 MB in a throwaway program.

### WP8 Model client and pictures for the cloud (P1 first answer, stop, network bytes)
- **Files:** `native_agent/planner.rs`; 8b: `picture/wic.rs`, `picture/jfif.rs`. After images and voice-side.
- **Change:** (a) one runtime and one client per bar conversation, `pool_max_idle_per_host(1)` as today, dropped with the conversation. Saves a TCP and TLS round per further task.
  `retry::never()` stays, so no request is sent twice. Never connect before consent; early only to a provider already approved in this session.
  (b) Wake `interruptible` by a signal instead of every 40 ms. (c) 8b only if Windows shows larger files than the reference: rebuild the Huffman tables in `jfif.rs`, which already parses the file. No new crate.
- **Risk:** (a) a server closes the idle connection: the request then fails instead of being repeated. Set an idle time shorter than common server limits.
- **Here:** local test server that counts connections: 2 tasks, before 2, after 1. Stop test: median from Stop to end, before about 20 ms (half a poll). `spec/opt/jpeg_huffman.py` (5 s) for the size of the effect.

### WP9 Voice wires wait instead of polling (P1 CPU, thread switches)
- **Files:** `native_voice/transport.rs` and the new wire code. With the author of voice-side.
- **Change:** one inbox for received messages and for sends, so the thread sleeps until something is there. Today up to 100 wake-ups a second per wire (`pump` at most 10 ms), plus 5 ms loops in `voice/windows.rs run`.
- **Safety kept:** close, stop and the time limits of each wait stay.
- **Here:** a test with a silent fake socket for 2 s that counts loops: about 200 before, < 10 after.

### WP10 The app at rest (idle CPU, GPU, RAM, threads; helps both phases)
- **Files:** `app.rs` (`hide_bar`, `apply_ink`, `place_mascot`, commands at 1491, 1541, 1615, 1625, 1794-1804), `src/main.ts`, `src/ui/{controller,mascotSprite}.ts`, `public/mascot/*.svg`. After voice-page.
- **Change, in this order:** (1) hide the WebView with its window (`Webview::hide`, today only the native window is hidden), so that the page stops drawing. Not while a task, a held question or a conversation is open; show the page first, then the window, so that the approval is not late.
  (2) Take the 5 constant animations out of `glide-sitting.svg` and pause the mascot when it is covered or hidden; a still mascot after some seconds changes the look: the owner decides.
  (3) Tokio with 2 workers, **after** the blocking key and permission commands above moved to `spawn_blocking`. (4) `controller.ts` starts its ticker only during a task.
- **Risk:** (1) a page that sleeps shows a question late: that is the approval display metric. Measure before and after.
- **Here:** `spec/opt/idle/m.py` (8 s per case, headless Chromium), `tests/controller.test.ts`; a thread count of a Tokio runtime.

### WP11 Lighter start of the driver process (P2 start, RAM)
- **Files:** `src-tauri/build.rs:60-66` (delay load exists for `vayun-mcp`, MSVC only).
- **Change:** delay load what the driver never calls (audio, WinHTTP, shell dialogs). Nothing used for stop or for releasing input may be in the list.
- **Gain:** unknown; the readers counted 32 imported DLLs in a debug GNU exe (I did not count again).
- **Here:** `objdump -p` import list only. The gain shows only on Windows.

### WP12 Reading text in a picture (P1 observation, stop)
- **Files:** `native_agent/ocr.rs`.
- **Change:** keep one engine per thread, hand over pixels instead of a PNG that is decoded again, look at the stop flag while waiting. The 2 s limit stays.
- **First answer this:** the reference read the UI Automation tree, not pixels, so this step may be slower than the reference in P1. Measure (part 3) before changing.

### WP13 The kit (owner of wave2/bench)
- **Files:** `qa/phase_*.py`, `native/phase-check/src/main.rs` (`compare` flags only `next > v`, so equal passes, though the rule asks for better).
- **Add:** reference against itself (shows the noise and the smallest gain that can pass); voice on, silent, off; a static test window for capture; the question on the bar; the list of values where equal is accepted, with reasons; timing rows with and without the CPU cap.
- **Here:** the kit's own Python tests.

### WP14 Files that nobody loads (disk space)
- **Files:** `doctor/native/package.rs:46-51`, `doctor/native/package/windows.rs:9`, `voice_setup/packaged.rs:31`, `src-tauri/tauri.vision-win.conf.json`, scripts `windows-native-inputs.ps1`, `build-windows-native-runtime.ps1`, `build-windows-app.ps1`.
- **Change:** leave `vayun_vision.dll` (243,712 bytes) out of the native package now; `vayun_speech.dll` (686,080 bytes) once voice-side links the crate. The build with Python still needs both. Lists and tests change in the same commit, so that the doctor still finds every missing or changed file.
- **Here:** `bin/check <wt> doctor`; sum of the package list before and after.

**In parallel now** (no unfinished work in the files): WP1, WP3, WP4 (on driver-capture, without `picture/`), WP6 steps 1-4 and 6, WP11, WP13, WP14 (first DLL).
**After images:** WP2, then WP6 step 5; WP8. **After voice-side:** WP7, WP9, second DLL. **After voice-page:** WP10. **After a decision:** WP5, WP1 (memory limit), WP10 step 2.
**Merge first:** driver-capture was cut from 3b1265f, before the later rounds on 025a440 that changed `native_agent/desktop.rs`, `desktop/driver.rs` and `session.rs`. Do WP2 on the main line and merge it into the driver branches, not the other way round.
**P2 reference:** WP1, 2, 4 (picture part), 7-10 are shared code. State for each whether it is in the frozen P2 reference; both sides must be built with the same profile.

## 3. What only the owner's Windows PC can show

1. Size of the release exe and of the installer, for 025a440 and for each merge.
2. First launch of a fresh exe, apart from warm starts (virus scan and cold cache).
3. Driver start to `hello`: C# and Rust; private memory, working set, handles, threads and loaded modules of both trees.
4. Time of the first and second app list with cold and warm shell (WP3).
5. From a directed click to the checked picture, C# and Rust, for a button that changes something and one that does not (WP5).
6. Capture at 1080p and 4K: time, PNG bytes of GDI+ and of ours for the same window, GPU and `dwm.exe`.
7. Bytes of the WIC JPEG against Pillow with `optimize=True` for the same picture at 85, 65, 45 and 30.
8. How often the exact comparison refuses because of a blinking caret.
9. Text by OCR against the reference's tree read: time and CPU for the same window.
10. Voice on: bytes read, time to ready, CPU in 60 s of silence.
11. `IsVisible`, CPU, GPU and RAM of the WebViews after `hide`, and the time from a question to its display on a bar that was hidden.
12. 100 starts and closes with and without the 10% cap. If the 0.6 s steps vanish, the owner decides which rows run without it.
13. Real input, screen capture consent, UAC and lock screen. None of this may run without the owner asking for it.

## 4. Not worth it

| Idea | Reason |
|---|---|
| Shorter settle, grace or time limits; skip the picture check or the window check | They are safety or correctness. WP5 and WP6 make them cheaper instead. |
| Remember a hash by time and size | A changed file with the same size and time would pass. |
| Merge the 7 messages per observation (`resolve` 4, `capture` 3) | 1-3 ms in all (0.677 ms per empty round [record]). Maybe last. |
| Fewer copies of the reply (`serve.rs publish`) | base64, JSON and decoding take about 0.3 ms [me]; 2-3 MB peak. WP6 step 5 removes the largest one anyway. |
| PNG `Fast` or no compression | 1.5-5.8 ms, but 35-57% more bytes; loses the network row. |
| zlib-rs, another JPEG crate | New dependency and exe size for a few ms. |
| `panic = "abort"` | Held keys and buttons would not be released. |
| A driver that never ends | Loses "after stop" and idle RAM. Keep the 60 s. |
| Weaker or cached parent check in the driver | It stops other programs from starting the driver. One snapshot per start. |
| One TLS library; one `windows` crate version | Large change; WinHTTP and `windows-ocr` are separate on purpose. |
| Shrinking licence files, the hourly update check, the hook for ended windows | Bytes, one wake-up an hour, and a safety part. |
| A code fix for slow closes (605-3570 ms) | Windows recorded the exit after 1.4-2.1 ms. Probably the CPU cap (0.4). |

## 5. How this was checked

Opened by me at the named place, except: import count of the exe, exe size estimate, Chromium numbers, 4K and mixed picture numbers (all [reader]).
Measured by me: `pix-3`, `pix-s`, `pix-z` and `jpeg_huffman.py`, once each, on a loaded machine. Not run: any build, the test suites, Wine, live tests, real input, model calls.
Corrected against the readers: the reference also lists apps before its first request, so only the driver starts are extra; the hash covers four binaries and two JSON files, not six binaries;
the slow closes are probably the CPU cap. New here: the 2.5 s name budget (WP3), the Huffman difference (8b).
