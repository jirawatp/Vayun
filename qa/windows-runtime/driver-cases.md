# Where the Windows driver cases went

28 December 2026. The Windows package has no Python and no C# any more. Three
checks on Windows went with them: the Windows part of `driver-patches`, the job
`bridge-windows`, and the Windows part of `background-mode.yml`, which was the
only one with real input. This page says for each case which test of the
[Rust driver](rust-driver.md) has taken its place, or why the app does not need
the case. It was made by reading. `git show 8591d05:<path>` has the old files
of this repository, and `scripts/computer-use.ref` names the commit of the
C# driver.

- **Test**: a test that was already there.
- **New**: a test written for this page.
- **Not used**: the app never asked the driver for it, so it was not ported.
  The driver refuses the request.

Rust tests are named without their module. Those of the driver are in
[`desktop_driver`](../../src-tauri/src/desktop_driver/), those of its client in
[`native_agent/desktop`](../../src-tauri/src/native_agent/desktop/). The tests
marked with an asterisk use the real pointer or real windows. They run in Wine and in
the [hosted check](rust-driver.md#the-hosted-check), and nowhere else.

**No case showed wrong behaviour in the Rust driver.** The hosted check has not
run yet, so nothing on this page was seen on real Windows.

## The C# driver's own tests

`tests/native/windows/` of computer-use, run by `IntentTests.csproj`.

### Input to a covered window: `DirectedInputTests.cs`

| Case | Now |
|---|---|
| `Click`, also with a stop between the halves | Test: `a_click_is_one_press_and_one_release_in_the_controls_own_units`, `a_right_and_a_double_click_use_their_own_messages`, `a_takeover_ends_a_double_click_without_a_made_up_release` |
| `PointReceiver`: another control is at the point before the next event | New: `another_control_at_the_point_gets_nothing` |
| `UnknownRelease` | Test: `a_release_without_an_answer_is_unknown_and_not_repeated`, `a_press_without_an_answer_is_cancelled_and_never_released` |
| `ConfirmedEmptyDispatch` | Test: `time_that_runs_out_before_an_event_counts_only_the_ones_before` |
| `RevokeBeforePreparation` | Test: `an_unfit_window_gets_nothing`, `a_busy_window_is_left_alone` |
| `MessagePointReceipts`, `QueuedClickReceipt`, `PreferQueue` | Test: `the_position_is_posted_only_in_the_background_and_in_time`, `a_window_without_controls_gets_a_posted_click`, `both_halves_of_a_double_click_take_the_same_way`, `a_press_nobody_saw_arrive_is_never_called_complete` |
| `QueuedDragReceipts`, `DragCaptureTransfer` | Test: `a_drag_goes_under_a_shield_from_the_first_to_the_last_message`, `a_nested_drag_is_one_release_and_one_capture_on_the_same_thread`, `only_the_first_capture_of_the_awaited_window_and_thread_counts` |
| Deadlines of one event and of the gesture | Test: `a_program_that_answers_slowly_gets_the_whole_drag`, `a_press_that_is_handled_very_late_is_dropped` |
| `ForegroundHistory`, `Observe` | Test: `every_change_of_the_front_window_is_counted_once`, `a_change_on_the_desktop_is_reported_even_if_it_was_undone` |
| `PointerEntry` | Test: `the_first_real_touch_takes_over_and_a_resting_cursor_does_not` |
| `TryCapture`, `QueueRecipient` | Test: `a_queue_that_cannot_be_shared_still_gets_the_messages`, `a_queue_that_was_not_left_is_reported_and_ends_the_driver`, `a_queue_in_use_is_not_joined`, `a_window_that_comes_to_the_front_while_joining_is_left_at_once` |
| `PointerFrame`: a press on a title bar or a border | Not used. A point outside the client area is refused, by the app and by the driver |

### Drags: `AppHeldDragTests.cs`, `HeldDragTests.cs`

The C# driver could hold a button over several requests (`drag_begin`,
`drag_move`, `drag_end`) and gave the press to a second process. The app only
sends whole drags. Of these cases, the part about one drag applies.

| Case | Now |
|---|---|
| `Takeover`, `ChangedDuringTakeover` | Test: `a_touch_on_the_shield_ends_the_drag_at_once`, `a_shield_that_is_gone_ends_the_drag`, `a_capture_that_was_renewed_for_the_person_is_not_cancelled` |
| `StepBudget` | Test: `a_program_that_answers_slowly_gets_the_whole_drag`, `a_drag_has_one_step_for_eight_pixels_and_at_most_sixty` |
| `Coordinates`, `MovingEndpoints`, `DirectedWindowPixels` | Test: `a_gesture_follows_a_moved_window_and_not_a_resized_one`, `a_point_follows_a_moved_window_and_not_a_resized_one`, `points_are_packed_as_two_signed_halves`, `strange_requests_are_refused` |
| `InitialCleanupPosition`, `Cancellation`, `BridgeCleanupFailure` | Test: `a_cancel_during_a_drag_lets_the_window_drop_it`, `a_cancel_does_not_overtake_a_posted_press`, `a_window_that_ignores_the_cancel_loses_the_mouse`, `a_stopped_drag_in_a_covered_window_is_dropped_and_not_let_go`\* |
| `BridgeDisconnect`, `IdleBridgeExit`, `ProxyLostReply`, `ProxyTransportFailure` | Test: `closing_the_pipe_stops_the_running_request`, `a_client_that_stops_reading_ends_the_loop`, `a_driver_that_dies_in_a_drag_leaves_no_window_with_the_mouse`\*, `a_press_in_a_window_is_dropped_once_and_only_after_the_driver_ended` |
| `DesktopLoss` | Test: `a_locked_or_sleeping_desktop_refuses`, `power_messages_change_the_state_and_odd_ones_do_not`, `a_drag_stops_when_anything_changes` |
| `UnresponsiveOwner` | Test: `a_program_that_answers_slowly_gets_the_whole_drag`, `a_window_that_ends_gets_no_further_message` |
| `Expiry`, `QueuedCancellation`, `IndependentAddress`, `RuntimeAndBridge` | Not used: sessions of a held drag. The nearest are `an_open_operation_expires_without_another_request` and `a_late_cancel_does_not_reach_the_next_request` |

### Windows and pixels

| Case | Now |
|---|---|
| `WindowLifetimeTests.cs` | Test: `process_lifetime_cases`, `a_reused_handle_process_or_thread_is_another_window`, `a_window_that_cannot_be_identified_gets_no_record` |
| `IntentTests.cs` `TargetOrder`: which window lies directly above | New: `the_window_above_is_the_first_one_a_person_can_see`, `a_window_that_moves_during_the_walk_costs_one_more_walk` |
| `PreviewHandoff.cs`, `test_windows_preview_transport.py` | Not used: the live preview in the browser of the C# project. The app has pictures (`a_changed_window_or_desktop_is_an_error_and_nothing_is_remembered`) and the region stream (`only_the_same_window_in_plain_sight_counts`, `the_stream_shows_the_window_as_it_is_until_it_moves`\*) |
| `CheckRawPointer`, `CheckGlobalWindowClick`, `CheckCapturedClickOptions` | Test: `the_windows_own_capture_gets_the_click`, `a_changed_or_blocked_place_gets_no_pointer_input`, `a_click_needs_a_known_picture_of_its_window`, `two_clicks_never_become_a_double_click` |
| `CheckWheelRequest`, `CheckCoordinateWheel` | Test: `pages_become_wheel_events`, `a_page_is_three_notches_and_fractions_round_to_even`, `the_wheel_waits_until_the_new_window_knows_the_cursor`, `a_wheel_event_is_never_repeated` |
| `DesktopKeyBatch.Owned`: a modifier the person holds | Changed on purpose: a held modifier refuses the input. `a_changed_or_blocked_field_gets_nothing`, `a_batch_cut_anywhere_gives_back_what_is_down` |

### Typing in a covered window

`WindowKeyboardTests.cs`, `VirtualKeyboardTests.cs` and `WindowPasteTests.cs`
test how C# found a text field and which of five ways it took. The app has one
way, of its own: characters to the one plain edit control of the approved
window. It pastes only into the window in front.

| Case | Now |
|---|---|
| `AssertProgress`, `LateHandoff`: what counts as sent | Test: `partial_or_uncertain_text_is_never_replayed_or_completed`, `a_stale_receiver_or_user_stop_never_gets_a_cleanup_key`, `rechecking_and_sending_share_a_single_deadline` |
| `UnboundChords` | Test: `literal_text_and_edit_characters_never_generate_key_chords`, `navigation_is_a_single_checked_pair` |
| `ActivationLifetime` | Test: `admit_only_writable_unicode_editors_with_a_positive_mask_query`, `location_uses_the_checked_window_origin_and_rejects_clipped_controls` |
| `ColdDocument`, `ReinspectDocument`, `SharedDocument`, `RangeReplacement`, `WindowPasteTests`, `VirtualKeyboardTests` | Not used |

### Controls through UI Automation

The app did not use this part of C#. The Rust driver has its own, smaller
[`elements`](../../src-tauri/src/desktop_driver/elements/). Its rules are tested
with stand-ins, because Wine has no working UI Automation. With a planted list
[`controls.rs`](../../src-tauri/src/native_agent/desktop/driver/joined/controls.rs) and
[`lists.rs`](../../src-tauri/src/native_agent/desktop/driver/joined/lists.rs)\*
run the app against it. The hosted check also reads a real program
(`a_program_of_windows_lists_its_controls`\*) and switches a checkbox of one by
its number (`a_checkbox_of_a_covered_program_is_switched_by_its_number`\*).

| Case in `IntentTests.cs` and the files beside it | Now |
|---|---|
| `CheckAddressedObject`, `CheckRecreatedPeer`, `CheckLastObjectRoute`, `ReadSubscriptions` | Test: `an_element_that_is_not_the_approved_one_any_more_is_left_alone`, `an_element_keeps_its_number_and_no_number_is_used_twice`, `only_the_last_list_of_a_window_can_be_used` |
| `CheckPrimaryClick`, `IndependentClickActions`, `CheckIndependentClick`, `PartialActionEvidence`, `PartialExpansion`, `ExpandedComboClick`, `CheckScroll`, `CheckElementWheel` | Test: `every_action_reaches_its_element_once_and_is_checked_afterwards`, `no_answer_to_an_action_is_unknown_and_a_refusal_is_not`, `no_action_brings_a_window_to_the_front_unnoticed` |
| `CheckReplace`, `CheckIndependentEdit`, `CheckInheritedEditor`, `CheckEditProtocolIdentity`, `CheckSegmentedRangeContract`, `SelectionProgressTests.cs` | Test: `text_is_replaced_only_if_it_was_completely_seen_and_is_still_the_same`, `a_password_is_never_read_or_set`. Replacing a part of a text: not used |
| `CheckClickAfterMenu`, `CheckDirectedMenu`, `CheckVisibleSubmenu`, `CheckMenuNegotiation`, `CheckDismissedSubmenu`, `CheckPopup` | Not used. A classic menu is listed and never operated: `a_classic_menu_is_shown_but_never_used` |
| `CheckInputReserve`, a program that hangs | Test: `a_program_that_hangs_costs_its_list_but_not_the_driver`, `an_action_that_hangs_ends_the_driver_and_a_stop_before_it_sends_nothing` |
| `GeometryRecoveryTests.cs`, `CheckImageViewport`, `CheckScrollChangedViewport`, `CheckWheelAfterPatternWithdrawal`, `CheckPasteEvidence`, `CheckKeyPreparation`, `CheckClickContinuation` | Not used: input to a control by a point that was worked out from its rectangle |

## The Python tests of the C# driver

| File | Now |
|---|---|
| `test_windows_foreground_click.py` (5) | Test: `clicks_remain_bound_to_the_capture_and_exact_image_pixel`, `an_rpc_success_cannot_confirm_partial_or_global_delivery`, `the_window_in_front_gets_every_kind_of_approved_input`\* |
| `test_windows_background_operations.py` (6) | Test: `the_read_session_needs_window_capabilities_without_global_permission`, `every_dispatch_requires_its_exact_read_origin_and_pin`, `raw_pointer_delivery_requires_complete_process_local_impact`, `a_cumulative_activation_stamp_must_cover_the_operation_and_stay_unchanged` |
| `test_windows_background_keyboard.py` (1) | Test: `a_whole_string_is_checked_before_the_first_message` |
| `test_windows_virtual_input.py` (32), the part about receipts | Test: `an_effect_is_never_lowered`, `a_receipt_cannot_confirm_more_than_was_measured`, `ambiguous_input_receipts_are_not_success`, `cancellation_after_queueing_prevents_a_pipe_write`, `a_stop_during_a_click` |
| The same file, the part about MCP, clipboard routes and popups | Not used |
| `test_windows_native_build.py` (2) | Obsolete: how the C# compiler was called |
| `test_windows_input_guard.py` (5), `test_windows_worker_input.py` (10) | There is no guard process. The job object and the pipe do its work: `the_driver_ends_with_its_pipe_and_says_nothing_else`, `the_driver_ends_with_the_app_even_if_the_pipe_stays_open`, `an_input_that_may_still_be_held_retires_the_driver`, `the_driver_ends_with_an_app_that_is_killed`\* |
| `test_worker_job_strays.py` | The driver starts no program: `the_window_in_front_gets_every_kind_of_approved_input`\* and `a_covered_window_gets_its_input_and_the_desktop_none`\* find no child of it |
| `test_capture_settle_scope.py` | Test: `a_capture_waits_half_a_second_after_our_input_and_not_otherwise`, `a_picture_right_after_our_input_waits_for_its_effect` |
| `test_click_observe_none.py` | Not used: the driver never looks by itself after a click. The app asks for each picture |
| `test_helper_broker.py`, `test_connection_desktop_env.py`, `test_execution_session.py`, `test_worker_prepare_native.py`, `test_mcp_worker_failures.py` | The Python worker, which only macOS and Linux still have. `driver-patches` runs them there |

## The job `bridge-windows`

| Case | Now |
|---|---|
| `test_stdin_reader.py` (7) | No program on Windows reads its orders with Python. The pipes of the driver and of MCP: `a_foreign_cancel_or_a_broken_line_ends_the_stream_and_releases`, `a_line_without_a_usable_id_ends_the_stream`, `only_complete_bounded_frames_cross_the_pipe`, `pump_delivers_each_line_then_says_the_stream_ended` |
| `test_driver_options.py` (3) | Obsolete: they looked for the patch in the Python package. Its two options are part of the driver |
| `test_forced_end.py` (1) | The worker is a thread of the app and ends with it. Its driver: `the_driver_ends_with_an_app_that_is_killed`\* |
| `test_end_to_end.py`, Chinese text and a Chinese user folder | New: `other_letters_in_a_folder_a_program_and_a_title_arrive_whole`. The driver and a program both run from folders with Thai, Chinese and accented letters, and the title has them too |
| `test_background_input.py` (5) | Test: `a_policy_asks_for_every_step_and_background_input_never_takes_over`, `background_input_is_opt_in_for_real_windows_tasks_only`, `background_tasks_follow_the_settings_and_never_take_the_real_mouse`, `private_steps_cannot_enumerate_escape_or_use_an_alias_even_in_preview`. Other systems keep the Python test |
| `test_always_ask.py` (30), the agreement for repeated clicks | The watched button asks three times instead, for the model, for pictures of the screen and for a number of clicks within a time. Each answer counts once, and a pause or a new instruction ends it: `a_single_consent_cannot_be_extended_reused_or_recovered_after_interruption`, `watch_uses_three_one_time_consents_and_stops_at_the_limit`, `watch_cannot_reuse_other_routes_and_denial_or_interruption_discards_candidates`, `watch_proposal_needs_an_explicit_matching_goal_and_opt_in`. The side of the bar: the tests of `hands.rs` |
| `test_watch_area.py` (about 90), what ends a run | New: `whatever_changes_ends_the_run_and_nothing_more_is_clicked`\*, `a_pause_or_the_persons_hands_stop_it_at_every_check`, `a_change_around_or_over_the_area_stops_it`, `new_words_in_the_area_stop_it_and_counters_do_not`, `three_clicks_without_effect_end_it`, `a_target_that_stays_away_ends_it_after_frames_or_time`, `a_model_that_fails_or_is_too_slow_ends_it` and their neighbours in [`area/tests.rs`](../../src-tauri/src/native_agent/area/tests.rs) |
| The same file, the question and the first block | New: `an_area_is_part_of_the_window_away_from_its_buttons`, `the_question_has_our_words_and_the_windows_text_beside_it`, `the_picture_in_the_question_outlines_the_area_and_marks_the_target`, `the_first_picture_after_the_yes_must_show_what_was_agreed_to`, `clicks_in_an_area_show_its_picture_first_and_report_their_end` |
| The same file, clicks and the age of pictures | New: `the_block_is_clicked_in_each_new_place_up_to_the_agreed_number`\*, `a_picture_older_than_the_limit_is_never_clicked_on`, `a_block_past_the_edge_is_not_clicked_and_the_answer_says_so`, `a_flash_of_the_pressed_block_is_no_reaction` |
| The same file, the stream | New: `frames_take_the_place_of_the_driver_and_it_still_looks_each_second`, `a_check_that_takes_too_long_gives_the_frames_up`, `a_stream_that_is_not_there_disagrees_or_breaks_leaves_the_driver`, `the_frames_end_with_their_owner_with_the_driver_and_with_a_pause`\* |
| The same file, a log line for each click and a driver without the patch | Not used. The Windows app keeps no log of a run, and its driver never looks by itself after a click |

## The Windows part of `background-mode.yml`

`qa/live/background.py` played five cases with the Python bridge.

| Case | Now |
|---|---|
| `driver`, `act`, `covered`: gestures in a window under another one | `a_covered_window_gets_its_input_and_the_desktop_none`\* |
| `typing` | `the_window_in_front_gets_every_kind_of_approved_input`\*, `text_with_a_new_line_long_text_and_rare_keys_arrive_complete`\*. In a covered window: only the tests with stand-ins above |
| `task`: several steps with a question before each | The tests of `private_drive_tests.rs`, without a real window |
| The page in a real browser | **Open.** The test window is a plain Win32 window. Nothing sends messages to a covered Chromium window. A person has to try it |

## What real Windows can do differently from Wine

Read once with the documentation beside it. In each case the driver refuses
or says that the result is unknown. None of them leads to a click somewhere else.

| Risk | If it happens |
|---|---|
| The hook for window events needs a message loop on its own thread | It has one, with the hook, the power messages and nothing else on it. No hook, no session. A thread that ends makes every watched window count as ended |
| A capture needs a dispatcher queue on its thread | `CreateFreeThreaded` does not. The thread is in the multithreaded apartment. No frame in time costs one picture |
| WinRT without a package identity | Captures of a window and the queries of the driver do not need one, by the documentation. Otherwise every picture is refused, which the hosted check shows first |
| Hiding the cursor needs build 19041, hiding the border Windows 11 | The driver asks if the first one exists. On an older build the cursor may be in the picture. The border is never switched off |
| The graphics device is lost | That picture fails, the device is dropped, the next picture makes a new one. Without a graphics card the software device is tried |
| The visible frame is smaller than the window rectangle | A picture must have exactly one of the two sizes, or it is refused |
| Pixels depend on the DPI mode of the thread | The process asks for real pixels before its first thread and reads the answer back. Without it the driver does not start |
| `AttachThreadInput` fails, or changes the key state | Refused: the messages go without a shared queue. Not confirmed on leaving: the driver ends. The state of the keys is written again after joining |
| `GetGUIThreadInfo` says nothing, for example for an elevated window | No input |
| `SendInput` accepts only a part, or nothing | What was pressed is released once. Zero accepted counts as unknown, not as unsent |
| Several displays, also left of or above the first | A point is aimed at the middle of its pixel over the whole desktop. A layout that changed since the picture stops the input. A gap between displays is refused |
| `GetWindowDisplayAffinity` fails for an ordinary window | **Everything would be refused.** The documentation says that it succeeds only for a layered window. In use it is known to answer for others too, but nobody confirmed it here. The driver takes no answer as a protected window. The hosted check shows it at once |
| The content of a store app belongs to another process than its frame | A click or a key into Calculator or Settings is **refused**, by the app and by the driver, because the control at the point has to belong to the approved process. The C# driver allowed it, the app's own client in Rust never did. To allow it, the content window of exactly that frame would have to pass every check for itself, the one for rights above all. That needs a real Windows to look at |
