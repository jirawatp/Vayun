# What the Python version could do on Windows and the native build cannot

An audit from 28 December 2026, made before [round 20](../migration-20.md) was joined. Check each entry against the code before you build. [round-21.md](round-21.md) has the decisions and says which stream closes which number. Line numbers are those of commit `b58829d`.

## 1. In Background mode I keep using my mouse and keyboard while Vayun works, and the task is not paused.

Severity blocks, size M.

**Promised:** docs/using.md:10 ("touching the mouse or keyboard does not pause it: you keep using the computer while it works") and docs/using.md:21-22. Also shown in the UI: src/settings/settingsView.ts:464-466 ("In Background mode this applies only when a step takes over your controls").

**Python:** bridge/openskydive_bridge/session.py `_hands_pause` (returns true in Background only while a step takes over the controls; comment dated 2026-12-21) and `hands_only_taking_over=self._background`. Tests: bridge/tests/test_show_app.py:455 test_background_mode_never_pauses_for_your_mouse_or_keyboard, and :542, :615.

**Rust at the audit:** src-tauri/src/native_agent/session.rs `watching_input` (about 465-479) is true for every task with mode "act", with no exception for `background_planner()`. native_agent/input_monitor.rs:303-345 polls every 250 ms and calls `pause_for_input` (session/hold.rs:117-127), so the first mouse move pauses the task. app/handoff/route.rs `paced` turns this off only when the person switched the pause off for all modes. Even then a step needs an unchanged input counter: desktop/driver/directed.rs `desktop_unchanged` requires inputActivity == "no" (464-478), and the edit path says "Any change to the human input counter must interrupt the operation" (about 624). So working beside the task still makes steps fail as uncertain.

**How to close it:** Do not watch the person's input for a task that was started in Background mode. Keep the watch for Act with the setting "Send input directly to controls" (using.md:66 promises the pause there). For addressed input, compare the target window, its focus and its picture instead of the global input counter. Port the test_show_app.py cases. This changes a pause rule, so the maintainer should confirm it. It restores the documented rule and does not loosen Act.

## 2. In Background mode, a step that needs the real mouse or keyboard asks me first, brings its app forward and runs. Typing also works in normal apps such as a browser.

Severity blocks, size L.

**Promised:** docs/using.md:10 ("A step that needs the real mouse and keyboard ... still asks first and brings its app forward"). docs/using.md:20-22 describes the pause during such a step.

**Python:** bridge/openskydive_bridge/gate.py:644-666 (a takeover step always asks) and authorizer.py (brings the app forward, brings yours back at the end). Tests: test_show_app.py:485, 498, 519. Only the separate setting "Send input directly to controls" refused takeover.

**Rust at the audit:** route.rs `in_background` uses the same strict worker for Background mode and for that setting. native_agent/background_drive.rs:14 and docs/mcp.md:307-308: never global input, never opens an app or brings one forward. Typing works only into a focused standard Edit, RichEdit20W or RichEdit50W (desktop/win32/background/editor.rs:86), one line of up to 200 characters or 11 editing keys (background_drive.rs `editor_input`), at most 3 edits per task (`edits`), and only text that stands literally in the request. Browsers, Electron and custom-drawn fields cannot be typed into. The planner is told that it cannot continue.

**How to close it:** For Background mode only (not for the direct-input setting), offer a takeover step: its own question that says the app comes forward and the shared mouse and keyboard are used, then the existing foreground path (session/reach.rs plus desktop.rs `write`) with the input pause active, then give the previous app back. wave3/elements does not cover this: its scope keeps typing to a field that already has focus. If the lead does not want it, correct using.md:10, 20-22 and the settings text.

## 3. Guide mode tells me, step by step and in its own words, what to click and what to enter, with a circle on the exact place.

Severity blocks, size L.

**Promised:** docs/using.md:12 ("The agent shows you each step to do yourself") and :56 ("a guide's pointers"). The mode is in the panel (Ctrl+4) and in MCP begin/run_task.

**Python:** bridge/openskydive_bridge/preamble.py:10-19 `_GUIDE` (looks first, one step at a time, title such as "Click Export, top right", spot by computer.point) and mapping.py `guide_step` (circle of radius GUIDE_RADIUS at the real coordinates).

**Rust at the audit:** native_agent/planner/guide.rs:9-19 allows only about 40 fixed control names in English and Thai. `title` (35-72) produces only fixed sentences such as "Click the intended control", "Type your text in the intended field" and "Check the shortcut shown in the app before using it". Any other name rejects the whole answer, and the rules forbid text to type, key names and coordinates. It is one read and then a list of at most 16 steps for one app. Hosted models use the same decoder (planner/pictures.rs `Seen::read` calls guide::decode). A circle comes only after a second question, only for a listed name that text recognition finds, only in the bar and only on the main screen (session/walk.rs:88-126).

**How to close it:** Add a guide step with a bounded plain-text title from the model (cleaned, no direction marks, at most the usual title length) and an optional point inside the approved picture, shown one at a time with a fresh approved read between steps. Mark the text as the model's words. No input route is needed, so nothing becomes less safe. Reuse Next and the circle of session/walk.rs. Before that, or without it, using.md:12 must say what Guide really shows.

## 4. Dry run shows me a plan I can judge before I press "Run it for real".

Severity should, size M.

**Promised:** docs/using.md:11 ("The agent plans and shows each step") and README.md:83 (Dry run can receive visible text and screenshots, so it looks at the app).

**Python:** bridge/openskydive_bridge/preamble.py `_DRY` ("Look at the screen first ... one computer_use call per step with a short imperative title") and mapping.py `dry_step`, which shows that title.

**Rust at the audit:** native_agent/planner/dry.rs:18-59 replaces every step with a fixed label such as "Preview a click" or "Preview typing in the focused field". App name, target and text are discarded, and the worker never looks at a window. docs/rust-migration.md:745-750 states this. A plan of several clicks reads "Preview a click" again and again. Hosted and MCP Dry runs use the same decoder.

**How to close it:** Close to blocking: the mode still runs and is safe, but its answer is of little use. Show the app name and a bounded title or the proposed text in the person's own bar (it is their own request and their own model), and keep the fixed labels for an MCP client if needed. In a second step allow one approved read first, as Act does. Keep "nothing is clicked or typed".

## 5. Guide and Dry run do not stop when I move my mouse. In Guide I am the one who clicks.

Severity should, size S.

**Promised:** docs/using.md:21 (the pause is described for Act mode) and src/settings/settingsView.ts:464 ("In Act mode only, your input pauses Vayun").

**Python:** bridge/openskydive_bridge/session.py `_hands_pause`: "never in Guide or Dry run, where your hands do the work". Tests: test_session.py:735 test_a_dry_run_never_pauses_since_it_clicks_nothing and test_live_voice.py:1048 test_in_guide_mode_hands_on_the_desk_do_not_pause_when_speech_ends.

**Rust at the audit:** native_agent/session.rs `watching_input` also returns true for `preview_only()`, which is every worker with --local-preview, --local-dry or the hosted Guide and Dry flags, and for text handoffs. input_monitor.rs `poll` then pauses the task. Only the follow-along part of Guide (`task.walking()`) is exempt. While a slow model plans, touching the mouse pauses a task that can send no input. The Rust test disabled_or_preview_tasks_do_not_poll_the_desktop covers only a plain worker without these flags.

**How to close it:** Return false from watching_input for Dry and Guide, except during the approved capture if its freshness check needs it. The capture already checks the window and its age itself. `watched()` (session.rs, about 596) demands an active watch for Guide and must be changed with it. Add the bar's real flags to the test.

## 6. After I press Allow, Run or Resume I can move the mouse away without the task pausing again.

Severity should, size S.

**Promised:** docs/using.md:24 ("What you pressed to start the task or to resume doesn't count").

**Python:** bridge/openskydive_bridge/hands_off.py:19-26: GRACE 2.0 s, CHAIN 0.5 s. Input that follows the press closely is part of it, a separate later press is not. test_hands_off.py and qa/windows-runtime/hands-off-cases.json hold the cases.

**Rust at the audit:** native_agent/input_monitor.rs `watch`, `accept` and `interrupted` compare with the counter at the moment of the answer, so any later movement pauses at once. The test the_hands_off_cases_of_the_bridge_hold_and_none_is_looser asserts this stricter result. Because every input asks on Windows, the person clicks Allow at every step and moves the pointer away each time. The reports of the engine and voice-task streams name it as an open decision.

**How to close it:** Decision for the maintainer, since it touches the pause. Safe form: inside the grace, connected input moves the baseline for the pause only. The check directly before input stays as it is, so no click goes out while the counter moves. Port the grace cases of hands-off-cases.json.

## 7. I see what the agent is doing in clear step titles in my language.

Severity should, size M.

**Promised:** docs/using.md:166 (the picked language "is named to the task model ..., which then writes its step titles and answers in it"), README.md:63-64 ("to write its steps and answers in Thai"), docs/mcp.md:118 (`title` of act), docs/using.md:154-155 (looking-around animation from the Drive step title).

**Python:** bridge/openskydive_bridge/preamble.py `_TITLES` and `_LANGUAGE`, mapping.py `_step`.

**Rust at the audit:** native_agent/session.rs:2169-2182 builds every Act title itself: "Foreground window · click", "Background window · read". The planner rules (planner.rs:65-80) have no title field, and `instructions` (1200-1213) gives the language only to the final done message. The title that an MCP client sends with act is used only for the caution text (session.rs:91-104) and in previews, never shown as the step in Act. src/ui/mascotSprite.ts:45 waits for a title that starts with "Looking at ", which this build never sends.

**How to close it:** Let the planner add an optional bounded title, tell it the language, clean it as other model text, and show it next to the fixed kind and app, which stay the trusted part. In Drive show the client's title the same way, marked as the client's words. Use the title also for the risk caution. Update the mascot hint.

## 8. With a model that sees pictures, Vayun also reads the text and the buttons of the window, not only the visible picture (long pages, small targets).

Severity should, size L.

**Promised:** docs/privacy.md:1206 ("the screenshots and accessibility text of the apps the agent works in"), docs/jiuwen-agent.md:17-22, and src/settings/taskModes.ts (Qwen Omni and Streaming: "gets your request, window text and screenshots").

**Python:** The computer_use read(view="tree") for every model. preamble.py, first_look.py and id_ledger.py work with it.

**Rust at the audit:** native_agent/planner/pictures.rs:218-219 and planner.rs:76-78 tell the model that there are no element IDs. A hosted or picture model gets the newest picture only and must point at pixels. Text outside the visible part is reachable only by scrolling, with a question for each scroll. By its task text, wave3/elements covers MCP Drive and text-only tasks, not planners with pictures.

**How to close it:** Once wave3/elements has the element read, offer it to picture planners too: after an approved read, the numbered list goes with the picture and a click may name a number. The question must then name the extra kind of data, and docs/privacy.md must list it. Until then correct the two texts in taskModes.ts, which promise window text on Windows.

## 9. I press "Follow up" after I stopped a task (or after a cloud task failed) and it goes on from there.

Severity should, size M.

**Promised:** The UI offers the button: src/ui/view.ts:138, 724-728 (failedButtons, stoppedButtons) and src/core/overlayState.ts:397-408 ("the person's own can be followed up as a new task while the notice shows").

**Python:** bridge/openskydive_bridge/session.py `follow_up` and `_with_recap`: any earlier turn is told again. Tests: test_session.py:582 test_a_follow_up_the_bridge_has_no_memory_of_is_told_what_came_before and :2271.

**Rust at the audit:** After Stop the page uses a new task id, and src-tauri/src/agent.rs refuses it on every route: cloud (needs !stop_sent, about 634-656, "Start a new request without the previous cloud turn."), text Act and Guide ("... without the previous text task."), Dry ("... without the previous dry run.") and the rest by `NOT_CONTINUED` (:33, :740). After a failed hosted task the id is the same, but session.rs:1448-1453 ends it with recall::FORGOTTEN because `remember` runs only from `done`. A local model accepts the follow-up of a failed task if its worker still runs. docs/rust-migration.md:1001-1002 documents the rule.

**How to close it:** Call `remember` also when a task is stopped or fails, with the summary "Stopped" or the fixed reason, and let `Kept::is` accept the new id that the page uses after Stop (send the old id beside it, protocol/fixtures.jsonl first). The new question about the earlier turn stays. A smaller alternative is to hide the button on Windows where it can only be refused.

## 10. I can paste a long request or a long text into the box.

Severity should, size M.

**Promised:** docs/using.md:125 ("The box grows with your request"). The page sets no maximum and shows no limit.

**Python:** No limit in bridge/openskydive_bridge/session.py or protocol.py.

**Rust at the audit:** native_agent/planner.rs `preview_goal` is `plain(goal, 4096)`: 4096 UTF-8 bytes, about 1365 Thai or Chinese characters. A longer request ends with refusal.rs REQUEST. For a follow-up the new text, the previous request and the previous summary together may have 4096 bytes (session/follow_up.rs:35), so a normal follow-up after a long answer in Thai can be refused.

**How to close it:** Raise the limit of the request and the recap (for example 16 KiB each) together with the size of the question that shows it, and count the recap apart from the new text. At least tell the person in the box before sending. Keep the checks for control characters and picture data.

## 11. The agent or my MCP client can look at the whole desktop: taskbar, tray, desktop icons, two windows side by side.

Severity should, size M.

**Promised:** docs/mcp.md:130-133 ("Without `app`, they are desktop coordinates"), docs/mcp.md:577 ("the same app or desktop scope"), protocol/mcp-action.json (description).

**Python:** The driver's `computer.read()` returned the whole screen, and test_mcp_server.py has observe_reads_the_screen_or_one_app.

**Rust at the audit:** native_agent/desktop/protocol.rs:20-21, 141-145: a read without an app returns only the picture of the window in front. desktop.rs `write` accepts coordinates without an app only against that same window. The planners must name an app for every action (planner.rs:68, `valid_action`). Opening apps and Windows-key shortcuts work and replace the most common uses.

**How to close it:** Add a separate approved read of one display for foreground Drive and Act, with a question that says that everything on the screen is shared. Private mode and Background keep refusing it. A click on the taskbar then needs a proof of the shell window under the point. If this is not wanted, change mcp.md:130-133, :577 and the two protocol descriptions.

## 12. Vayun works behind a company proxy (cloud models, cloud voice).

Severity should, size M.

**Promised:** No doc promises it by name. docs/privacy.md:1182-1183 implies it: only the Demo and policy bridges are started without "inherited HTTP proxies", so an ordinary bridge got them.

**Python:** The bridge inherited HTTP_PROXY and HTTPS_PROXY from the app. live_gemini.py:146, live_openai_realtime.py:185 and live_qwen.py:231 call websockets.connect without turning proxies off. chat_wire.py:131 turns the proxy off on purpose for the local model only, which shows that it applies otherwise.

**Rust at the audit:** native_agent/planner.rs:383 and planner/failure.rs:107 `.no_proxy()`, native_voice/transport/words.rs:154 `.no_proxy()`, doctor/native/ping.rs:123, voice_setup/packaged/download.rs:63. docs/setup-check.md:39 and docs/privacy.md:589 say so. Where only the proxy can reach the internet, no hosted task can start.

**How to close it:** For hosted HTTPS destinations only, honour the proxy that Windows or HTTPS_PROXY names, by CONNECT so that the content stays encrypted. Never use it for loopback. Name the proxy in the connection check and in docs/privacy.md. Not verified: the HTTP client inside openJiuwen (not installed here) and the native voice WebSocket path.

## 13. The read-only task policy: ask about an app with its text only, with my own local server, and ask follow-up questions.

Severity should, size M.

**Promised:** docs/task-policy.md:18 (the example has "actions":["tree"]), :24-28 (tree, image or both; any keyless loopback origin), :37-38 (Dry run and Guide), :40 ("The first task and its follow-ups share one conversation"), :49 (app notes). README.md:95-96 names the policy.

**Python:** bridge/openskydive_bridge/task_policy.py:32-90. Tests in bridge/tests/test_task_policy.py.

**Rust at the audit:** The documented example is refused: native_agent/policy.rs `bind` returns "This Windows task policy requires image reads only." It also accepts only the built-in Ollama and LM Studio addresses. app/handoff/refusal.rs POLICY_USED, POLICY_REQUEST and POLICY_PROFILE limit it to one new Act request with one picture and no follow-up. app.rs also drops notes and history. It is stricter, so nothing leaks.

**How to close it:** When the element read of wave3/elements exists, allow `tree` for the one app, several approved reads and a follow-up in the same process. Accept a loopback Custom server without a key. Until then rewrite the page for Windows with an example that runs.

## 14. I answer the permission questions of a run_task in my MCP client, also when a hosted or picture model does the work.

Severity minor, size M.

**Promised:** docs/mcp.md:526 ("For a handoff, use `run_task` with `wait=true`") and the switch "Ask in my MCP client first" in Settings → MCP connections.

**Python:** Core plus bridge/tests/test_mcp_forms.py (handoff_can_receive_a_question_before_acceptance_but_not_approve_another_task). The bridge put no model-dependent limit on it.

**Rust at the audit:** native_agent/session.rs:945-957 gives every question of a visual handoff, a hosted model, hosted pictures, a background planner and the background editor an id that starts with native-private. src-tauri/src/remote/forms.rs:63 keeps those in Vayun. Only the handoff with captions to a local model and foreground Drive reach the client, although a handoff to a picture model is now the normal case.

**How to close it:** Questions still work in Vayun, so nothing is lost but comfort. Either allow the form for a hosted or visual handoff when the question needs no picture and names nothing the client may not see, or list in mcp.md:526 which handoffs always ask in Vayun.

## 15. The switches "Ask before sending, deleting or paying" and "Ask before every click or keystroke" change when Vayun asks.

Severity minor, size S.

**Promised:** src/settings/settingsView.ts:455-461 and docs/using.md:39-46.

**Python:** bridge/openskydive_bridge/gate.py:596-666, authorizer.py `update_input_settings`.

**Rust at the audit:** native_agent/gate.rs:1-4 says that no engine calls it. Every read and input asks (accepted by the lead). `input_settings` changes only the Demo (session.rs:1112-1117) and pauses a running task for review. The two switches have no effect on a real Windows task, and nothing says so.

**How to close it:** On Windows show the two switches as fixed on, with one line that says every step asks. Leave them working for Demo. Change using.md:39-46 for Windows. Do not loosen the questions.

## 16. My picked language is used by Gemini voice to understand my speech.

Severity minor, size S.

**Promised:** docs/using.md:167-168 ("GPT Realtime, OpenRouter and Gemini") and docs/live-voice.md, section Setup, "My language" (line 358 on wave2/voice-side: inputAudioTranscription.languageCodes).

**Python:** bridge/openskydive_bridge/live_gemini.py:90.

**Rust at the audit:** wave2/voice-side native/realtime/src/voice/gemini.rs: the comment at `Session::open` says the language prompt is not sent, and the setup sends "inputAudioTranscription": {}. GPT Realtime and OpenRouter do get their hint.

**How to close it:** Send languageCodes with the BCP-47 code of the saved language (the table is in bridge/openskydive_bridge/languages.py) and retry once without it if the setup is refused, as Python does. Add a wire test.

## 17. My app notes also apply in Private mode and in Background tasks.

Severity minor, size S.

**Promised:** docs/using.md:31-33 ("A task gets an app's notes when its request names the app"), with no exception in that section.

**Python:** bridge/openskydive_bridge/session.py (scope.notes_for) and test_app_notes.py in_private_mode_only_the_shared_apps_notes_reach_the_agent.

**Rust at the audit:** src-tauri/src/app.rs `skip_notes` leaves them out silently for Private, Background and Classic. native_agent/session.rs `consume_notes` refuses them there. docs/private-mode.md:37 says that no saved notes go along, but nothing tells the person at that moment. Also, notes of more than 16 KiB for one request refuse the whole task (app_notes.rs, refusal.rs NOTES), and a Store app in front is not recognised without its name in the request.

**How to close it:** For Private mode pass only the notes of the picked app, with the count in the first question, as the bar does elsewhere. For Background pass the notes of the named app. If not, add the exception to using.md:31-33.

## 18. The panel shows which model works on my task.

Severity minor, size S.

**Promised:** src/ui/view.ts:545-560 `taskModelLabel` ("so the person can tell a realtime model from their configured one"), protocol event task_model.

**Python:** bridge/openskydive_bridge/session.py sends task_model right after thinking on every run (test_brain_choice.py each_run_says_its_model_right_after_thinking).

**Rust at the audit:** native_agent/session.rs:1564-1570 sends it only `if self.dry_plan()`. In Act, Guide and Background the label stays empty. The first question does name the model.

**How to close it:** Send the same event for every worker with a planner, with brain true for realtime models. The page and the fixtures already know it.

## 19. Changing the mode or Private mode while a task runs does not end the task.

Severity minor, size S.

**Promised:** docs/using.md:39-42 says that the privacy switches take effect in the running task. For the mode the page keeps the task (src/ui/controller.ts sends set_mode).

**Python:** bridge/openskydive_bridge/session.py `_take_mode` (test_session.py set_mode_does_not_change_a_run_already_under_way) and `_private_mode`.

**Rust at the audit:** native_agent/session.rs, about 1191-1199: set_mode or private_mode ends a background, Private, one-app, Classic or visual handoff task with RESTRICTED. Other planner tasks pause for a new review.

**How to close it:** Ending on a change of Private mode is right, keep it. For set_mode, which only concerns the next task, keep the running task as it is.

## 20. "Streaming" hears me and acts in one Gemini session, which makes it faster.

Severity minor, size XL.

**Promised:** docs/live-voice.md, "Choose the desktop task model" (lines 253-254 on wave2/voice-side: "uses one Gemini Live session to hear you and to act: it is faster") and src/settings/taskModes.ts ("Faster, but it may get steps wrong.").

**Python:** bridge/openskydive_bridge/one_session.py and live_brain.py (GEMINI_LIVE), __main__.py `_one_session`.

**Rust at the audit:** Voice and tasks have a session each. native_agent/planner/realtime/gemini.rs opens a session per proposal and returns JSON through one function call. wave2/voice-side already corrected the note in taskModes.ts for Windows ("On Windows voice and tasks have a session each, also with Gemini"). Same abilities, more connections, and the word "Faster" has not been measured for this wire.

**How to close it:** Do not build the shared session now. Change live-voice.md for Windows and drop "Faster" from the Windows hint until it is measured. Later, keep one task connection open for the whole task, which gives most of the speed at size M.

## 21. A timing log of my runs (VAYUN_RUN_LOGS) to see where the time goes.

Severity minor, size S.

**Promised:** docs/jiuwen-agent.md:102-106, docs/live-voice.md:91, docs/privacy.md:1361, scripts/run-times.py.

**Python:** bridge/openskydive_bridge/run_log.py. Off by default (test_desktop_policy.py timing_logs_are_opt_in).

**Rust at the audit:** No Rust file reads VAYUN_RUN_LOGS (searched src-tauri/src and native). Setting it does nothing on Windows.

**How to close it:** It is a tool for developers. Either write the same content-free JSON lines from the worker (useful for the planned benchmarks), or say in the three docs that it is for macOS and Linux.

## 22. A Custom model server on another computer over plain http://.

Severity drop, size S.

**Promised:** docs/models.md:16-19 warns about it but allows it ("Use https:// for a server on another computer: over http://, others on the network can read the key and the screenshots").

**Python:** bridge/openskydive_bridge/model_config.py:126 took any address.

**Rust at the audit:** src-tauri/src/decision.rs:74 accepts http only for localhost, 127.0.0.1 and [::1]. planner/cloud.rs:89 uses the same check, so the task ends with "Enter a working server address in Settings → Models" (native_agent/hosted.rs:173-176).

**How to close it:** Keep it out: key, request and pictures would cross the network in clear text. Say in the refusal that a server on another computer needs https, and change models.md:18-19 for Windows.

## 23. The classic agent (VAYUN_AGENT=classic) with cloud models, Private and Background mode.

Severity drop, size M.

**Promised:** docs/jiuwen-agent.md:70-88 ("the same model settings, keys, modes, Private mode and checks", with steps to switch it on in Windows).

**Python:** bridge/openskydive_bridge/real_agent.py through agent_choice.py.

**Rust at the audit:** A small local profile only: app/handoff/refusal.rs CLASSIC and CLASSIC_PROFILE (local Ollama or LM Studio, no Private, Background or MCP). It has nothing that the normal agent lacks.

**How to close it:** Keep it out, and consider removing the profile. It existed to compare two Python agents. Say so in jiuwen-agent.md:63-90.

## Not settled by the audit

- Method: I only read files, git history and the reports of earlier streams. I ran no build, no test, no app, no live test and no model call, and changed no file in any repository. No fact comes from memory notes.
- Nothing here was seen on real Windows. How often moving the pointer after Allow really pauses a task, and whether Background steps fail as uncertain while the person types, needs one controlled check on a PC.
- Proxy: openJiuwen and its HTTP client are not installed here, so I could not confirm that model calls used the system proxy. The evidence is the inherited environment and the code comments. I also did not follow the native voice WebSocket to its socket.
- The guide circle works on the main screen only (session/walk.rs). I did not confirm whether the Python driver's desktop screenshot covered a second monitor.
- wave3/elements, wave3/area and wave3/cases are still being written (elements had uncommitted driver files when I last looked). I judged their scope from their task texts. Check the gaps about window text, the task policy and the Background editor again when they are merged.
- Voice was read on wave2/voice-side, which starts from an older base than wave3/base. After the merge check again that a voice task gets the merged routes and that the page texts match.
- bridge/tests has 181 test files. I read test names from about the first three quarters in alphabetical order (up to test_protocol.py) and searched the rest by topic, so a small behaviour in the last files can be missing here.
- I read docs/privacy.md and docs/rust-migration.md in parts and by search, not line by line. More stale sentences are likely there.
- I did not measure whether the native Streaming wire, with a new connection for each proposal, is faster or slower than an ordinary cloud model.
- docs/qwen-omni-live.md is a dated Chinese test record of the Python version from 2026-12-20. I treat it as history, not as a promise.

## Docs that are not true for Windows

- Line numbers are those of wt/driver (wave3/base) unless another branch is named.
- docs/using.md:10 and :20-22: Background does pause on mouse and keyboard and has no takeover step. See the first two gaps.
- docs/using.md:11 and :12: Dry run shows fixed labels, and Guide shows fixed sentences from a short list.
- docs/using.md:24: the press is forgiven, but the movement right after it is not.
- docs/using.md:33: "(on macOS)" is wrong now, because notes of the app in front work on Windows too. The section also misses the Private and Background exception.
- docs/using.md:39-46: the two confirmation switches change nothing for a real task on Windows, where every read and input asks.
- docs/using.md:53-58: true for most tasks, but Drive, /locate, a policy task and Demo take no change either, not only the classic agent.
- docs/using.md:67-68: "needs a local model that accepts images" is too narrow, because hosted, Custom, Qwen Omni and Streaming models work as well.
- docs/using.md:154-155: the looking-around animation from the Drive title never plays.
- docs/using.md:166-168: only the final answer follows the picked language, not the step titles, and Gemini voice gets no hint.
- README.md:63-64: steps are not written in Thai, only the answer.
- README.md:35-49 and :71-73: the Windows quick start and the note that a development run still uses Python become wrong when the compatibility code is removed.
- docs/task-policy.md, whole page: it describes a bridge. The example at :18 is refused, and :24-28 (tree, any loopback port), :37-38 (Dry and Guide), :40 (follow-ups) and :49 (notes) do not hold on Windows.
- docs/jiuwen-agent.md:63-90: says that classic has the same models, modes and Private mode and gives Windows steps to turn it on.
- docs/jiuwen-agent.md:95-109 (run log, list of apps), :131-135 (PyTorch on Windows) and :163 (watch_and_click offered on Windows by the old rule) describe the Python agent without saying so at that place.
- docs/models.md:18-19 (plain http to another computer is refused on Windows), :23 and :37-41 (bridge log), :86-95 (tasks run with the jiuwen agent).
- docs/mcp.md:130-133 and :577: a read without an app is the window in front, not the desktop. protocol/mcp-action.json has the same sentence for coordinates, which is right only inside that window.
- docs/mcp.md:192-193 ("A plan that needs to list windows is refused, even for the selected app") reads as a contradiction of :352-356, which says that a plan runs in the selected app.
- docs/mcp.md:226-233: "Leave the Handoff switches unset ... disable voice ... Private mode and background input", "No image or OCR goes to the model" and "Cloud Handoff remains experimental" no longer describe the installed build.
- docs/mcp.md:238-244 and :349-350: VAYUN_NATIVE_HANDOFF=0 and VAYUN_NATIVE_DRIVE=0 do not bring back a previous worker, they switch tasks off (refusal.rs HANDOFF_OFF, DRIVER).
- docs/mcp.md:526-528: hosted, picture and background handoffs always ask in Vayun.
- docs/live-voice.md:7-19: "support conversation only" is wrong once wave2/voice-side is merged (already removed there). On that branch :253-256 (one Gemini session, faster), :332-345 (early start, until that work lands) and :358 (Gemini languageCodes) do not hold for Windows.
- docs/live-voice.md:91: timing logs do not exist on Windows.
- docs/local-model.md:44-54 and :122-128: requirements such as no Private mode, no follow-up and direct command only change with wave3/area.
- docs/privacy.md:644-645: "The default route for direct tasks, voice, Private mode and background work still uses the Python bridge."
- docs/privacy.md:1206-1214: for Windows no accessibility text goes to the model today, and the list of running apps is not in the first request but goes only after its own question.
- docs/privacy.md:1435-1436: "The desktop app retains its separate Python agent and driver."
- docs/privacy.md:419-420 (conversation unavailable) and the sentence that starting a task ends a conversation, once voice control is merged.
- docs/rust-migration.md:326-332 (table with "still use Python"), the section "What still requires Python on Windows" (:332-372), :544, :617, :777, :1003 and :1496: all speak of a Python fallback that the installed build does not have.
- docs/rust-migration.md:226-256 (Background without pictures) when wave3/elements lands, and :1138-1150 (no steering in Background), because a change of a running background task is now taken (stream voice-task).
- src/settings/taskModes.ts, hints for Qwen Omni and Streaming: "window text and screenshots". On Windows it is pictures or short captions, not window text.
