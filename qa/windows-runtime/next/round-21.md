# Round 21: what Python could do and the native build cannot

The audit is [parity.md](parity.md) (23 gaps, each with the promise in the docs, the Python code, what Rust does today and a way to close it).
Verify each entry against the code before you build: it was written at an older commit. The rule of the owner: keep every feature and
every safety rule the version with Python had. A pause, a question or a refusal that is STRICTER than Python and takes a promised
feature away is a gap; closing it to exactly Python's rule is wanted and is not "weakening". Never go below Python's rule, and never
below the exceptions named here. Each restored rule gets a line in the report under `decisions`, so that the owner can read it.

General: on Windows every input still asks (accepted by the owner's lead). What a question shows is what a yes covers. Text written by a
model is marked as the model's words, cleaned (one line, no control or direction marks, bounded) and never replaces the trusted part of a
question (kind of action, app, target, what is shared, with whom).

HANDS (gaps 1, 5, 6, 19, then 2)
 H1 (1) A task started in Background mode is not paused by the person's mouse or keyboard, except while a takeover step runs. "Send input
    directly to controls" in Act mode keeps the pause (docs/using.md). Before each addressed input the target is proven by its window,
    process, geometry, focus inside it and its picture, not by the global input counter. If the person works in that very window (it has
    the focus or the pointer is over the place and the button is down, or its picture or focus changed since the approved read), the
    step is refused before the first event and the planner is told to read again. The driver stays as it is where it already follows the
    C# reference.
 H2 (5) Guide and Dry run are never paused by the person's hands. What a capture needs for its freshness it checks itself.
 H3 (6) Grace after a press that starts, allows or resumes: `hands_off.py` GRACE 2.0 s and CHAIN 0.5 s, for the pause only. No input goes
    out while the person's input still moves: the engine waits for a short quiet time inside the grace, takes that as its new baseline,
    and pauses as today if it does not get quiet. The check directly before input stays exactly as strict as it is. Port every case of
    qa/windows-runtime/hands-off-cases.json; change the test that asserts the stricter result to assert Python's, and say so.
 H4 (19) `set_mode` concerns the next task and leaves the running one alone. A change of Private mode ends or re-asks as today.
 H5 (2) Background mode only: a step that needs the shared mouse and keyboard may be proposed. It has a question of its own that says that
    the app comes forward and that mouse and keyboard are used, then runs the existing foreground path with its fresh approved read and
    all of its checks, with the pause by the person's hands active during it, and gives the front back to the app that had it (never by
    force, never to a window that is gone, and not if the person changed the front in between). gate.py and authorizer.py decide what
    Python asked and when it gave back. Never for "Send input directly to controls", never with Visible pixels only, and in Private mode
    only for the picked app. The planner is told what the step is for and that it is the exception.
NET (gaps 12, 16, 22 and the docs of 20)
 N1 Hosted HTTPS and the hosted voice and realtime sockets honour the proxy that Python honoured (HTTPS_PROXY/ALL_PROXY/NO_PROXY of the
    app's environment; on Windows also the proxy the person set in Windows if that can be read without new weight), by CONNECT, with
    normal TLS to the provider inside. Never for loopback or a server on this PC. Proxy credentials are a secret (redact, no log). The
    setup check, docs/setup-check.md and docs/privacy.md name the proxy as something the traffic passes. WinHTTP sockets: use WinHTTP's
    own proxy settings.
 N2 (16) Gemini voice sends the language codes of the saved language and retries once without them if the setup is refused, as Python.
 N3 (22) A Custom server over plain http:// on another computer works again, as Python allowed it with a warning: only for Custom, and
    the first question of every task to it, and the settings page, say that key, request and pictures cross the network unencrypted.
    Hosted presets stay https only. Loopback stays as it is. If this needs a change in the rules of decision.rs, keep one place for it.
 N4 (20) Do not build a shared Gemini session. Correct the docs and the hint in taskModes.ts for Windows.
GUIDE (gaps 3, 4, 7, 18)
 G1 (3) Guide steps in the model's own words, one at a time, with an optional point inside the approved picture (circle at that place),
    and a fresh read between steps. One yes may cover the reads of ONE app window for this guide, bounded in number and time and said in
    the question, as `session/walk.rs` already does. The person still does every click. Bar, hosted and local models, and MCP tasks as
    Python had them.
 G2 (4) Dry run shows the app, the kind and a bounded title or the proposed text of each step to the person who asked. As in Python the
    agent may look first: one approved read, as in Act. Nothing is clicked or typed. In Private mode and for MCP clients only what
    Python showed them.
 G3 (7) Act steps get an optional title by the planner in the person's language, next to the fixed kind and app. The title also feeds the
    risk warning (it can only add a warning, never remove one). In Drive the client's `title` is shown the same way as the client's words.
    `src/ui/mascotSprite.ts` hint for looking around works again.
 G4 (18) `task_model` goes out right after `thinking` for every worker with a planner, as Python did.
FOLLOW (gaps 9, 10, 14, 15, 17, 21)
 F1 (9) Follow up after Stop and after a failed task works on every route where Python had it. Protocol fixtures first. The question
    about the earlier turn stays.
 F2 (10) Requests and recaps of 16 KiB each, counted apart; the question still shows all that is sent (the panel scrolls); the box says
    before sending when a text is too long.
 F3 (17) App notes in Private mode (only the picked app's) and in Background, with the count in the first question.
 F4 (14) Questions of a hosted or visual handoff may go to the MCP client's form when Python's core allowed it, never a question with a
    picture, words of another app, or anything the client may not see. In doubt the question stays in Vayun, and docs/mcp.md says so.
 F5 (15) On Windows the two confirmation switches show as fixed on with one line that every step asks. Demo keeps them. Docs follow.
 F6 (21) VAYUN_RUN_LOGS: the same content-free lines as `run_log.py`, off by default, so that scripts/run-times.py reads them.
EARLY (early start of a task by voice, described below)
 E1 `Limits::early_start` of the voice crate stays false until this is built. Its flow exists (`native/voice-session`, `queue.rs`). No word of an unfinished sentence leaves this computer for the task's model, no question opens on half a sentence,
    nothing is captured or sent before the sentence ends.
 E2 Also: the page must not silently drop a voice_request while a task runs, and older refusals of voice in app/handoff.rs, agent.rs and
    refusal.rs that no longer match what voice can do go or become exact.
EYES (gaps 8, 11, 13, and open decisions of the driver)
 Y1 (8) A planner with pictures also gets the numbered controls of the approved window, as Python's `read(view="tree")` gave them: in the
    same read, named in the same question, bounded, with the same rules as the lists of the element work (labels decide about warnings,
    secrets and password fields blank, no other app). A click may name a number. Off with Visible pixels only. If a window gives no
    usable tree the picture goes alone, as today. docs/privacy.md and the texts in taskModes.ts say it.
 Y2 (11) A read of one whole display for foreground Drive and Act without an app, as its own question that says that everything visible
    on that screen is shared. Never in Private mode, for a task bound to one app, in Background, or by itself. Clicks from such a picture
    need the proof of the window under the point (taskbar and tray too) and the usual question naming that program.
 Y3 (13) The task policy: `tree`, several approved reads, follow-ups in one conversation and a keyless Custom server on this computer.
 Y4 Store apps (Calculator, Settings: a frame window of ApplicationFrameHost around a window of another process) can be read and clicked,
    as with C#. The frame and the window inside it are proven together; anything else with two processes stays refused.
 Y5 P7 of [driver-decisions.md](driver-decisions.md), made exact: a window whose display affinity is KNOWN to be set is refused. A query that fails is not a reason
    to refuse, because Windows itself leaves protected content out of the picture. Say it in rust-driver.md.
 Y6 `locate` is offered as in Python when the reviewed local files are there: no variable needed, VAYUN_NATIVE_LOCATOR=0 turns it off.
    `watch_and_click` keeps its own switch, because Python never offered it with a model on the CPU. `/locate-click` keeps its switch.
    Offer the tools in Private mode (picked app only) and to a task that voice started if Python did; a question with a picture must be
    read in the panel before a spoken yes counts.

# Early start in detail (stream EARLY)

* The page already sends `start` with `early: true`. Today `without_early` in the core refuses it. Let it through only when a
  conversation that controls tasks is on.
* The session accepts `early: true` only with that conversation attached. The task says `thinking`, prepares the driver and the planner,
  sends nothing, and stays behind a gate of its own (without the 2 s deadline of the other gate, at most 30 s + 3 s).
* `TaskControl` gets `hear(words, finished)`. While the task is behind the gate it replaces the goal. The finished sentence opens the gate
  with the whole text as the goal, and the first question shows that text.
* No request after all, voice off, or no end in time: `withdraw()`, which gives `stopped{withdrawn}` with no question and no step.
* The setting `earlyStart` counts the next time voice is switched on. Its text and docs/privacy.md change with it: "Vayun gets the task
  ready from half-heard words. Your task model gets nothing before you finish the sentence."
* Tests: the cases for joins, withdrawals and late words are in the crate (`tests/early.rs`). In the core: nothing is sent before the end
  of the sentence, withdrawal at each stage, and the finished text is the question's text. Python's tests: `test_early_start.py`,
  `test_early_speech.py`, `test_live_brain_early.py`.
