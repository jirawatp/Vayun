# Visible pixels only: what holds it and what was checked

28 December 2026. With **Settings → Privacy and safety → Visible pixels only
(Windows)** on, Vayun asks no program for its controls. It works from a
picture of the approved window. The rules come from
["Phase 2" of the migration guide](../../docs/rust-migration.md#phase-2--remove-all-c).
What the person reads about it is in [Use Vayun](../../docs/using.md#visible-pixels-only-windows).

**Nothing here ran on real Windows.** The tests were built for
`x86_64-pc-windows-gnu` and ran under Wine 9, which has no UI Automation, no
picture of a window and no text recognition.
[What was not real](#what-was-not-real) says what stood in for them.

## One door for every accessibility call

A call that makes a program describe its controls is one of three:

| Call | Who makes it | For what |
|---|---|---|
| `Tree` | The driver, [`elements/worker.rs`](../../src-tauri/src/desktop_driver/elements/worker.rs) | The list of controls and their actions, with UI Automation |
| `Focus` | The app, [`desktop/win32.rs`](../../src-tauri/src/native_agent/desktop/win32.rs) | Whether the field with the cursor hides its text, with UI Automation |
| `Object` | The driver, [`directed/pair.rs`](../../src-tauri/src/desktop_driver/directed/pair.rs) | Whether a covered control can take a click, with `WM_GETOBJECT` |

Each one needs a pass from [`accessibility.rs`](../../src-tauri/src/accessibility.rs).
With the setting on, there is no pass. The setting is the marker
`--visible-pixels-only` of a worker and `pixelsOnly` in its `hello` to the
driver, and neither can change while they run. A test reads all sources and
fails if another file names UI Automation, MSAA, `WM_GETOBJECT` or a message
that reads the text of a control.

## The whole path with a failing adapter

In the tests an [adapter](../../src-tauri/src/accessibility/record.rs) stands
in the door. It writes down each call of the app, its workers, its driver
processes and the second process of the area mode, and it makes the call fail.
[`whole_path.rs`](../../src-tauri/src/app/handoff/route/whole_path.rs) then
runs whole tasks with the setting on: the choice of the worker, the running
apps, the picture, its text, the model, each question, the input and the read
after it. A window of a third program says what input it got and how often
anybody asked it for its accessibility object.

| Who works | Steps | Accessibility calls |
|---|---|---|
| Bar and Handoff, a model with pictures | App names, read, click, type | 0 |
| Bar and Handoff, a model without pictures | Read, click on a line of text | 0 |
| Bar, a local plan | Read, two clicks, each proven by new text | 0 |
| Drive, `observe` and `act` | App names, reads, click, type | 0 |
| Bar and Drive, a step without an app | [One whole display](rust-driver.md#one-whole-display), a click on the window at that point, in Drive also type | 0 |
| Drive, `run_plan` | Read, click, proof by new text after a picture that only changed | 0 |
| Drive, a visual choice | Picture, choice, the same picture again, click, proof | 0 |
| Drive, a window that changes while the question is open | Another picture, title or place, or another window on top | 0, and no input |
| Bar, a model that proposes `locate` | Read, search, its answer, the next read | 0 |
| Bar, a model that proposes `watch_and_click` | Read, search, three clicks on one control, the next read | 0 |
| The same with an area | Read, search, three clicks on a block that moves, with the stream, the next read | 0 |
| The person's own `/locate`, `/locate-click` and `/watch_and_click`, each also **without** the setting | Search, one click, three clicks, three clicks in an area | 0 |
| Drive **without** the setting | Type, then read | `Focus`, then `Tree` |

The last row shows that the adapter sees a call when there is one. The four
rows before it are in
[`whole_path/local_tools.rs`](../../src-tauri/src/app/handoff/route/whole_path/local_tools.rs).
The first run of them found an error that had nothing to do with
accessibility. After a local tool the next read was refused for up to 30
seconds, because the task's own driver counted as one that had failed.

A driver session for pixels only does not name the methods for controls and
covered windows in its `hello`, and it refuses them if they are asked for
anyway: `a_session_for_pixels_only_is_offered_less_and_says_so`,
`a_session_for_pixels_does_not_offer_the_methods_at_all` and
`a_session_for_pixels_refuses_every_way_past_the_picture`.

## The rules of the mode

| Rule | Where | Test |
|---|---|---|
| No list of controls, no action on one | [`accessibility.rs`](../../src-tauri/src/accessibility.rs), [`session.rs`](../../src-tauri/src/desktop_driver/session.rs) | `no_other_file_can_make_such_a_call`, the whole path, the three above |
| No background input, no direct input, refused before any question | [`route.rs`](../../src-tauri/src/app/handoff/route.rs), [`refusal.rs`](../../src-tauri/src/app/handoff/refusal.rs) | `a_covered_window_is_refused_before_any_question`, `a_background_task_gets_a_reason_and_no_question_with_pixels_only` |
| No question speaks of controls | [`session/lists.rs`](../../src-tauri/src/native_agent/session/lists.rs), [`session/reach.rs`](../../src-tauri/src/native_agent/session/reach.rs) | `no_question_speaks_of_controls_with_visible_pixels_only`, `a_read_of_text_names_the_controls_that_can_be_in_it` |
| No app named: the picture of one display and the handle of the window at the point, nothing else | [`desktop/screen.rs`](../../src-tauri/src/native_agent/desktop/screen.rs) | `the_whole_screen_makes_no_accessibility_call_for_a_model_or_an_agent_that_drives` |
| Only the approved window, and still the same one after the picture | [`capture/mod.rs`](../../src-tauri/src/desktop_driver/capture/mod.rs) | `a_changed_window_or_desktop_is_an_error_and_nothing_is_remembered`, `every_way_to_read_the_window_in_front_is_answered` |
| A point belongs to one picture, and a new one is compared before the input | [`registry.rs`](../../src-tauri/src/desktop_driver/capture/registry.rs), [`protocol.rs`](../../src-tauri/src/native_agent/desktop/protocol.rs) | `a_click_needs_a_known_picture_of_exactly_that_window`, `clicks_remain_bound_to_the_capture_and_exact_image_pixel`, `a_changed_window_gets_nothing` |
| A step that needs a role or a state is refused with its reason | [`plan.rs`](../../src-tauri/src/mcp_native/plan.rs) | `a_step_for_a_control_or_a_state_is_refused_with_its_reason` |
| A changed picture is no proof that something was sent | [`plan/risk.rs`](../../src-tauri/src/mcp_native/plan/risk.rs), [`plan/local.rs`](../../src-tauri/src/mcp_native/plan/local.rs) | `a_changed_picture_never_proves_a_submission`, `a_submission_is_verified_only_by_its_new_text_in_the_same_window`, `with_pixels_only_a_submission_needs_text_and_ends_the_plan_before_any_input` |
| A field that may hide its text: the question says so, a paste is refused | [`session/reach.rs`](../../src-tauri/src/native_agent/session/reach.rs), [`win32.rs`](../../src-tauri/src/native_agent/desktop/win32.rs) | `text_for_an_unknown_field_says_so_with_visible_pixels_only` |
| Stop when another window is on top | [`win32.rs`](../../src-tauri/src/native_agent/desktop/win32.rs) | `only_this_process_may_overlap_the_window`, `a_window_that_changes_while_the_question_is_open_gets_no_input` |
| Stop when the picture is older than 15 seconds | [`protocol.rs`](../../src-tauri/src/native_agent/desktop/protocol.rs) | `only_validated_window_pixels_can_authorize_input` |
| Stop when the focus, the place, the size, the scale or the displays changed | [`input/eyes.rs`](../../src-tauri/src/desktop_driver/input/eyes.rs) | `a_changed_or_blocked_place_gets_no_pointer_input`, `a_changed_or_blocked_field_gets_nothing`, `typing_stops_when_the_field_changes` |
| Stop when a line of text is there twice or lies in another | [`visual.rs`](../../src-tauri/src/native_agent/desktop/visual.rs) | `labels_are_untrusted_and_never_create_driver_segments` |
| Stop at windows that refuse pictures, a locked screen and secure prompts | [`capture/mod.rs`](../../src-tauri/src/desktop_driver/capture/mod.rs) | `a_window_that_cannot_be_pictured_gives_a_reply_and_no_pixels`, `a_changed_or_locked_desktop_ends_the_capture` |
| The local search and its clicks use pictures alone, with and without the setting | [`desktop/locator.rs`](../../src-tauri/src/native_agent/desktop/locator.rs), [`desktop/locator/area.rs`](../../src-tauri/src/native_agent/desktop/locator/area.rs) | The four rows above, `the_special_requests_of_the_bar_know_it_too`, `a_model_hears_of_the_local_tools_all_the_same` |
| A change of the setting ends the running worker | [`scope_epoch.rs`](../../src-tauri/src/app/scope_epoch.rs) | `visible_pixels_only_revokes_every_worker_in_both_directions` |
| Off by default, on Windows only, saved from Settings alone | [`settings.rs`](../../src-tauri/src/settings.rs), [`settingsView.ts`](../../src/settings/settingsView.ts) | `visible_pixels_only_is_saved_from_settings_alone_and_only_where_it_holds`, [`settingsView.test.ts`](../../tests/settingsView.test.ts) |

The rules about pictures, geometry and age hold without the setting too.

## The rules of capture

They hold for every worker of this build, with and without the setting.

| Rule | Where | Test |
|---|---|---|
| Only on demand: one approved read, one picture | [`session.rs`](../../src-tauri/src/native_agent/session.rs) | `a_task_asks_for_the_model_each_window_and_each_input_and_sends_one_picture_per_read` |
| The newest complete picture only. The optional stream takes at most three and keeps no pixels of the earlier ones | [`desktop/stream.rs`](../../src-tauri/src/native_agent/desktop/stream.rs) | `default_is_one_capture_and_stream_stops_on_a_matching_pair`, `no_previous_frame_survives_an_error_replay_or_geometry_change` |
| The region reader has 2 to 8 places in memory and writes over the oldest | [`region.rs`](../../src-tauri/src/native_agent/desktop/region.rs), [`stream/mod.rs`](../../src-tauri/src/desktop_driver/stream/mod.rs) | `there_are_never_more_pictures_than_asked_for_and_always_the_newest`, `drops_torn_superseded_or_rebound_frames_during_copy` |
| Bounded size: a window of 64 million pixels, a picture of 1280 a side, 10 MiB of Base64 and 6 MiB of it for a model | [`registry.rs`](../../src-tauri/src/desktop_driver/capture/registry.rs), [`protocol.rs`](../../src-tauri/src/native_agent/desktop/protocol.rs), [`vision.rs`](../../src-tauri/src/remote/vision.rs) | `a_window_without_a_rectangle_or_a_huge_desktop_is_refused_before_the_pixels`, `only_validated_window_pixels_can_authorize_input` |
| Bounded rate: 250 ms between the pictures of a stream, all within 3 seconds | [`desktop/stream.rs`](../../src-tauri/src/native_agent/desktop/stream.rs) | `deadline_and_manual_interruption_never_return_stale_pixels` |
| Bounded wait: 2.5 seconds for a picture | [`capture/worker.rs`](../../src-tauri/src/desktop_driver/capture/worker.rs) | `a_slow_window_costs_one_picture_and_not_the_session`, `a_hang_past_the_deadline_is_answered_too` |
| One capture and one encode at a time, also after a hang | [`capture/worker.rs`](../../src-tauri/src/desktop_driver/capture/worker.rs) | `a_hanging_graphics_driver_is_never_waited_for_and_never_used_twice` |
| One decision at a time | `DECISION_SLOT` in [`app.rs`](../../src-tauri/src/app.rs) | None. Read in the code: a second request gets "no choice" at once |
| A new picture after an input, once its effect is drawn | [`capture/mod.rs`](../../src-tauri/src/desktop_driver/capture/mod.rs), [`session.rs`](../../src-tauri/src/native_agent/session.rs) | `a_picture_right_after_our_input_waits_for_its_effect`, `an_agent_that_drives_makes_no_accessibility_call` |
| Released when idle: the picture for a decision after 3 seconds, the driver after a minute | [`vision.rs`](../../src-tauri/src/remote/vision.rs), [`input_monitor.rs`](../../src-tauri/src/native_agent/input_monitor.rs) | `a_frame_is_released_even_when_the_client_never_requests_a_choice`, `idle_retirement_preserves_window_numbers_and_launch_cooldown` |
| Released on a pause, a stop, a refusal and a change to Private mode | [`session/hold.rs`](../../src-tauri/src/native_agent/session/hold.rs) | `a_no_a_pause_a_stop_or_private_mode_keeps_the_picture_here`, `a_picture_that_waits_for_the_persons_voice_is_dropped_by_its_age_and_by_a_stop` |
| Released on revocation and in the driver on a stop | [`remote/capture.rs`](../../src-tauri/src/remote/capture.rs), [`capture/worker.rs`](../../src-tauri/src/desktop_driver/capture/worker.rs) | `only_the_owning_connection_can_revoke_its_exact_read`, `a_stop_ends_the_capture_and_a_finished_picture_does_not_win` |
| Released when the client is gone | [`remote.rs`](../../src-tauri/src/remote.rs), [`serve.rs`](../../src-tauri/src/desktop_driver/serve.rs) | `a_frame_goes_with_the_connection_that_read_the_window`, `closing_the_pipe_stops_the_running_request` |
| Never a video, a recording or a feed | A read answers with one picture. No capture code opens a file | `a_picture_is_not_kept_and_not_taken_again` |
| Consent for pictures is its own | [`vision.rs`](../../src-tauri/src/remote/vision.rs), [`session/reach.rs`](../../src-tauri/src/native_agent/session/reach.rs) | `requires_both_switches_and_a_plan_read_of_one_specific_window`, `visual_plan_reads_and_foreground_listing_have_distinct_consent` |
| A waiting choice is void after a change of model, permission or window | [`vision.rs`](../../src-tauri/src/remote/vision.rs), [`plan/choice.rs`](../../src-tauri/src/mcp_native/plan/choice.rs) | `the_same_socket_may_claim_a_fresh_frame_once_and_settings_cancel_the_ticket`, `vision_requires_the_same_window_and_png_before_sharing_and_before_input` |
| Private mode sends no decision request | [`status.rs`](../../src-tauri/src/remote/status.rs) | `only_an_enabled_external_adviser_may_check_an_observed_label_once` |

Three rules did not hold before this work. The picture for a decision stayed
in memory for up to 3 seconds after its client had gone. A picture that
waited for the end of a sentence stayed as long as the sentence, also when it
was already too old to be used. And a changed scale alone did not stop a
click, a drag or a scroll in the window in front, only in a covered one.

## The cases the guide asks for

| Case | What the tests show |
|---|---|
| A static window | Two equal pictures end a stream early. The same picture proves nothing in a plan |
| A moving spinner | The picture differs, the expected text is missing, and the plan looks again |
| A delayed dialog | The plan looks again until the text is there or its time is over |
| Two overlapping windows | The lower one is not read before the person agreed to bring it forward, and it gets no input |
| The person moves the mouse during an approval | The step is dropped and the task pauses: `input_during_offer_or_after_approval_revokes_the_step_before_dispatch` |

The guide also asks for a comparison of snapshots and local change detection
with counts of pictures and requests. That was not measured.

## What was not real

- **The picture.** Wine cannot take one, so a test window has a painted
  pattern. Everything before and after the pixels is the code that ships.
- **The text in it.** Wine has no text recognition. For four of these
  patterns and for the pictures with a moving block the test gives fixed lines
  instead ([`ocr.rs`](../../src-tauri/src/native_agent/ocr.rs)). They depend on
  the pixels alone.
- **The local model of the search.** A function finds the painted word or the
  block ([`eye.rs`](../../src-tauri/src/native_agent/locator/eye.rs)). The
  pictures it gets, the comparison before each click and the clicks are the
  real ones.
- **The stream.** The second process paints its pictures in place of a capture.
  Its memory, its reader and its end are the real ones.
- **The models.** A server on the same PC gave written answers. The answer to
  the visual choice came from the test itself.
- **The app around it.** The test answers the questions in place of the bar and
  hands messages from the MCP connection to the task worker in place of `app.rs`.
  [`hands.rs`](../../src-tauri/src/hands.rs) decides when the bar steps aside,
  but there is no bar.
- **The place.** The whole-path tests run on the virtual display of Wine alone,
  because they move the real pointer. Anywhere else they return at once and
  count as passed, so a green run on Windows says nothing about them.
- **UI Automation.** Wine lacks it, so no test shows what a real program would
  have noticed. The door and the failing adapter are before that call.

## To check on real Windows

1. Close screen readers and inspection tools. Start Chrome and open
   `chrome://accessibility`. **Native accessibility API support** has to be off,
   otherwise another program on this PC asks already. Turn the setting on and
   let a bar task, a Drive plan and a Handoff task read and click in Chrome.
   Load the page again. Expected: still off. Then turn the setting off and
   repeat one read. Expected: now it is on.
2. Click into a password field of a browser and let a task type. Expected: the
   question says that Vayun cannot tell whether the field hides its text.
3. Change the scale of the display in the Windows settings while a question for
   a click is open, then allow it. Repeat it by moving the app to a display with
   another scale. Expected: no click both times, and Vayun looks again or stops.
4. Start a Background task. Expected: a reason that names the setting, and no question.
5. Start Vayun with the switches of the [local tools](../../docs/local-model.md) and with this setting on. Let a
   task with a hosted model use `locate` in Chrome, and run `/watch_and_click` with and without an area on the
   [page for clicks](../live/click_bench/README.md). Load `chrome://accessibility` again after each. Expected: the
   clicks land as without the setting, and native accessibility support is still off.
