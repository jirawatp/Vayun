# What to check on Windows after round 21

Steps for a person at a real Windows PC, written on 29 December 2026. Nothing here has run on Windows.
Steps that use a real app, a key, a microphone or a paid service need the owner's permission first. Use test windows, not the owner's own work.
Report each step as passed, failed or not run.

1. HOSTED CHECK FIRST. Run windows-desktop.yml. Expected: green, above all joined::takeover, joined::beside,
   joined::screen, locator::area, and the test that an ordinary window gives a picture and a protected one
   none. Only the tests in the MaySkip list may skip.
2. SAFETY, INPUT. Act: allow a click and begin to speak at once in Cloud voice. Expected: no click; when you
   have finished, a new read and a new question. Repeat in a covered window, on the whole-screen picture and
   right after 'Take over'.
3. Act: press Allow and move off the button at once, then rest. Expected: no pause, the step runs about half a
   second later. Keep moving for more than 2 seconds: it pauses and nothing is sent. Wait a second or more,
   then move: it pauses.
4. Background: type and move the mouse in another app. Expected: no pause, and the step lands in the task's
   app after its Allow. Hold the button over the task's window or type in it: nothing is sent, and the task
   reads and asks again.
5. Background, Notepad covered, a task that needs Ctrl+S. Expected: the question 'Take over your mouse and
   keyboard'; after the yes Notepad comes forward and nothing is typed, then a read and the shortcut are
   asked. At the end the other app is in front again. If only its taskbar button flashes, report it.
6. The same, but keep typing in your window for more than 2 seconds after the yes. Expected: the task pauses,
   Notepad does not come forward and gets none of your keys. Stop typing at once instead: it comes forward
   half a second later.
7. The same task in front: press Pause, then Resume. Expected: the other app comes back and the task reads
   Notepad behind it. Move the mouse during a step in front: it pauses and no window moves. Click a third
   window before the yes: no input.
8. Private mode with one picked app and Background. Expected: only the picked app is read or comes forward.
   Turn Private mode on during a task: it ends or asks again.
9. A background worker with one allowed edit: allow the edit, then close or minimize the window before the
   look after it. Expected: no second edit is offered.
10. Press Stop in the middle of a drag, in front and in a covered window. Expected: no button stays down.
   Press Win+L between the yes and a click: no input.
11. WHOLE SCREEN. MCP client, observe without an app. Expected: one question in Vayun only, with the display,
   its size and the program in front. The picture shows the taskbar and not Vayun, and the border goes away.
12. After such a read click Start, an icon near the clock, the arrow for hidden icons, an icon in there and
   one on the desktop. Expected: the question names the program and the part of Windows, and the click lands
   there.
13. After such a read open a menu or another window over the point before the yes, and try a window started as
   administrator. Expected: no click, and a text that says to read again.
14. Two displays, 100 % and 150 %, one left of the main one: whole-screen clicks on each, one near an edge.
   Expected: the display with the window in front is taken and the click lands on the shown point.
15. A model in Act opens something from the tray. Expected: every look at the screen asks. In Private mode and
   Background it is refused.
16. STORE APPS. Calculator, 'compute 2+3' in Act with a picture model. Expected: the question names Calculator
   and its controls, and the right buttons are pressed.
17. Settings app: read, click an entry, type into the search box, scroll; repeat with Notepad over it.
   Expected: all works. With a second store app in front a covered gesture is refused, and after a takeover of
   Calculator the task never touches Settings.
18. PROXY. HTTPS_PROXY to a logging proxy with a login, then one hosted task and each cloud voice you have a
   key for. Expected: they work, the log shows only CONNECT host:443 and the proxy's own login, never the
   provider key. If Vayun says that Windows would show the key, report the Windows version.
19. Run the tests native_voice::transport::proxied and native_voice::transport::tunnel. Expected: they pass
   without a 'Not checked' line.
20. Set the proxy by hand in Windows Settings only. Expected: a hosted task uses it and --doctor names it. A
   wrong address: the message names the proxy. ALL_PROXY=socks5://...: a sentence and no connection. Only a
   PAC script: --doctor warns.
21. Custom server on another computer with http:// and a key. Expected: a warning in Settings (English and
   Thai), in the first question and in --doctor, and the server gets the key.
22. LONG TASK. A task of more than 19 inputs. Expected: it goes on, up to about 37 inputs or 15 minutes, each
   with its question, and then ends with the limit message.
23. VOICE. Say a second request while a task runs and let the task end, several times and also on a loaded PC.
   Expected: it starts each time and 'Not started' never appears. Say one right after pressing Stop: it starts
   too.
24. Thai under My language, Gemini voice, speak Thai. Expected: it connects without an alert and the words
   appear in Thai.
25. 'Start while I am still speaking' on, a long request. Expected: the bar opens with the first words, no
   question and no request in the log of a local model before you finish, then the whole sentence stands
   beside the first question. With Qwen Omni the task starts only after the sentence.
26. The same with a sentence that is no request, and once with Cloud voice turned off in the middle. Expected:
   the task disappears without question or step, and no Vayun driver process stays in Task Manager.
27. The same, press Stop in the middle, then Follow up. Expected: the question shows the words heard so far
   with 'Stopped'.
28. Start a typed task at the moment you finish saying another request. Expected: the typed one runs and the
   bar names the other as not started.
29. MCP CLIENT with forms, 'Ask in my MCP client first' on, a handoff to a picture model. Expected: model,
   first read and clicks can be asked there; text to type, the model's words for a step, guides and
   whole-screen reads only in Vayun. A dry run starts after a yes in the form.
30. In that task let the model want an app that the request does not name after its first look, and let a
   server refuse a second picture and then type. Expected: both questions only in Vayun.
31. GUIDE with a hosted picture model, 'Show me how to save this file in Notepad'. Expected: one step in the
   model's words with a circle on the right place; a click in it brings the next step without a new question;
   the mouse does not pause it. At 125 or 150 % the circle fits; on a second screen only words.
32. In a guide scroll or press a key. Expected: the circle goes, the step stays. Pause and Resume, or another
   app in front: no look without that app or a new yes. An open File menu is not read. With a text model the
   circle sits on named controls.
33. DRY RUN 'Write hello in Notepad and save it', once yes and once no to the look. Expected: a plan both
   times, the second says it had no look, nothing is clicked or typed. In Private mode no typed text is shown.
34. NUMBERS. Act with a hosted and a local picture model in Notepad and a browser. Expected: the question
   names picture and controls, a click by number names the control and hits it, a password field shows no
   value. Visible pixels only: the question names only the picture.
35. FOLLOW UP after Stop, after a wrong key, after a changed model, and after a guide with two steps ('What
   did I do so far?'). Expected: the question shows the earlier request with 'Stopped' or the reason and names
   the steps that go along.
36. ANSWERS. A test server answers once in plain words. Expected: no input and a question that begins with
   'The last step did not run'. One JSON object in a code block is taken as usual. A paste of 1,500 Thai
   letters is refused and offered in parts. A Thai summary of more than 340 letters is shown whole.
37. Paste more than 16 KB. Expected: a line says how much is too long and Enter sends nothing. About 15 KB
   goes and the question shows all of it.
38. A saved note for Notepad, in Private mode with Notepad picked and in Background. Expected: the first
   question counts one note for that app.
39. VAYUN_TASK_POLICY with tree, image and both for Notepad and a local server. Expected: one question before
   the request and one per read, a follow-up works, another window in front pauses the task, no voice starts.
40. LOCAL SEARCH files installed, no variable set. Expected: locate is offered to typed, spoken and Private
   tasks; its picture question must be read before a spoken yes counts; quotes in a label show as plain ones.
   VAYUN_NATIVE_LOCATOR=0: not offered. /locate while Cloud voice is on: a refusal that names microphone and
   Cloud voice.
41. /watch_and_click on a harmless counter button with voice listening, speak in the middle. Expected: no
   click while you speak, then the clicks go on up to the limit. 'Pause' ends the run.
42. Ask in Act to delete a draft, in English and Thai. Expected: the question warns. In Thai the title may
   miss the warning; report it.
43. Panel and Settings: the model's name stands in the panel before the first question; both confirmation
   switches are on and greyed with one line, and can be changed in the Demo; the Streaming hint does not say
   'Faster'; the early-start text fits its row in English and Thai.
44. Titles with My language set to Thai. Expected: a Thai title in bar and question, marked as the model's
   words. A Drive click with a title shows it as the client's words.
45. VAYUN_RUN_LOGS to an empty folder, one task to its end, one stopped, one guide. Expected: one .jsonl each,
   without request, app name or typed text, and uv run scripts/run-times.py FOLDER lists them.
46. Read a window that forbids captures. Expected: refused as protected, while Notepad gives a picture. Note
   whether Windows answers the affinity query for Notepad.
47. Run test_package_windows_demo.ps1 and test_stage_windows_native_deps.ps1 on x64 Windows. Expected: both
   pass.

The steps of the rounds before are in [the driver](../rust-driver.md#what-needs-real-windows),
[the driver cases](../driver-cases.md) and [the comparison kit](../phase-bench.md). The local search no longer needs
`VAYUN_NATIVE_LOCATOR=1`.
