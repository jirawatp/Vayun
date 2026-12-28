# Decisions about the Rust desktop driver

They settle the questions that were open when the C# driver was mapped. O-numbers are those questions.

P1 Process model. The driver is a separate child process of the same vayun.exe (`--desktop-driver`), in the client's job
   object with a cleared environment and pipes. Text in the specs that assumes an in-process thread does not apply:
   the client keeps its writer-thread checks (driver.rs 329-363), its 15 ms wait loop and input_monitor in ITS process.
   The driver has its own guards (deadline, cancel line, window, desktop, held keys) and never relies on the client's.
   No supervisor or helper processes. A graphics or UI Automation call that hangs is ended by the client's kill.
P2 Untitled application list: leave out the result-level `scope` (picker.rs refuses it, so the Private picker cannot work
   with the C# driver). The titled reply keeps `scope`. Test both against the real decoders.
P3 Names, option B: the titled query also resolves the Shell label of the matched window, so an app picked by its label can
   be read. The match stays exact and never partial; two different apps with the same label are ambiguous and refused.
   It ships together with the fast lookup, with its own tests. The label cache lives in one session.
P4 Failed window capture (O8): answer with the reply shape the client already refuses without retiring the driver
   (`image.stopReasons`), so that one failed frame does not cost a 30 s pause. Identity, scope or protocol errors stay errors.
P5 Settle clock (O9): an accepted directed press, wheel or edit also starts the 500 ms settle time, not only global input.
P6 64 Mpx limits (O10): keep as in C#. List it as a known limit.
P7 Windows with display affinity (O3): refuse, by name, before capture and before input by coordinates. Cloaked: refuse capture.
P8 Elevated windows (O4): as today, readable, not drivable.
P9 PNG: `Balanced`. It may be tuned at the end-of-phase benchmark, not now.
P10 Region stream: ported as `--desktop-stream`, not dropped, so that the area mode of watch_and_click has a producer.
P11 Global input, zero events accepted: UNKNOWN, as today. The 30 s pause after a failed write stays. The desktop mutex keeps its name.
P12 A modifier the person holds (ctrl, alt, shift, win): refuse before the first event of typing or a click; before each
   further character stop and report UNKNOWN. Never release a key the driver did not press.
P13 Pacing: 10 ms between typed characters (200 characters must fit the 2.5 s budget), 15 ms between drag moves.
P14 Swapped mouse buttons: global input translates, so that an approved left click arrives as the primary button (SendInput
   works on physical buttons). Read SM_SWAPBUTTON directly before each press and use the same physical button for its release.
   Directed messages are logical and are not translated. Mark as needing a real Windows check.
P15 The person's own click just before ours counts in the double-click cadence only if that needs no input hook; otherwise leave it.
P16 Directed route: a stop or deadline before the first action stays UNKNOWN. The queued route is on by default, as in the C# code.
   Accept the fail-closed refusals before DOWN. Do not add a queue-idle check to the plain wheel.
P17 Drag shield: caption "Vayun". Cannot be shown: refuse before DOWN. Lost during the drag: stop the drag and clean up.
P18 Lost protection must be covered. In C# a standby process cleans up when the input owner dies. Here the CLIENT does it: if the
   driver process ends while a directed press is outstanding, the client sends WM_CANCELMODE once to the one bound window,
   only if window handle, process, thread and creation time still match and that window's thread still reports the capture it
   had. Global input: the driver releases in Drop and on panic; a killed driver is reported as UNKNOWN, as today.
P19 Lid closed and display off: one shared module, used by global and directed input alike.
P20 Integrity: test again directly before the first event of every input.
