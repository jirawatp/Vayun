// Copyright (c) Huawei Technologies Co., Ltd. 2026. All rights reserved.
// Ported to Rust and changed by Vayun from the openJiuwen computer-use Windows driver
// (https://github.com/openJiuwen-ai/computer-use, commit a42ba925ad758566959737faf4af3d5f4f3e957c,
// os_adapter/windows/Sources/Read/NativeRead.cs, Sources/Objects/NativeStore.cs). Licensed under the Apache License, Version 2.0. See LICENSE.
//! A desktop made of values. No Windows call runs here.
use super::{system::fake::Fake, *};
use crate::desktop_driver::{
    request::fake::Manual,
    wire::{Code, Failure},
};
use std::time::{Duration, Instant};

fn desktop() -> (Fake, Windows) {
    let fake = Fake::new();
    let windows = Windows::new("s".into(), Arc::new(fake.clone()), fake.registry.clone());
    (fake, windows)
}

fn request() -> Request {
    Manual::new().request(Duration::from_secs(6)).0
}

/// Three programs: one with a plain window, one with a label, one hidden.
fn sample() -> (Fake, Windows) {
    let (fake, windows) = desktop();
    for (pid, name) in [(4, "notes"), (6, "ApplicationFrameHost"), (8, "service")] {
        fake.process(pid, name);
    }
    fake.window(40, 4, "Draft");
    let calculator = fake.window(60, 6, "Calculator");
    fake.change(calculator, |w| {
        w.application_id = Some("Microsoft.Calculator!App".into())
    });
    let hidden = fake.window(80, 8, "Draft");
    fake.change(hidden, |w| w.visible = false);
    fake.desk()
        .labels
        .insert("Microsoft.Calculator!App".into(), "Calculator".into());
    (fake, windows)
}

fn binding(reply: &Value, row: usize) -> Binding {
    let window = &reply["windows"][row]["window"];
    let text = |key: &str| window[key].as_str().unwrap().to_owned();
    Binding {
        session: "s".into(),
        instance: text("instance"),
        root: text("window"),
        surface: text("surface"),
        capture: None,
    }
}

fn refused<T>(result: Result<T>) -> Failure {
    result.err().expect("a refusal")
}

#[test]
fn a_title_names_one_window_of_one_program() {
    let (_, mut windows) = sample();
    let reply = windows.titled("Draft", &request()).unwrap();
    assert_eq!(reply["kind"], "applications");
    assert_eq!(reply["session"], "s");
    assert_eq!(reply["platform"], "windows");
    assert_eq!(reply["scope"], "runningWindows");
    assert_eq!(reply["stopReasons"], json!([]));
    assert_eq!(reply["windowTitle"], json!({"title":"Draft","complete":true}));
    let [app] = &reply["applications"].as_array().unwrap()[..] else {
        panic!("{reply}")
    };
    assert_eq!(app["displayName"], "notes");
    assert_eq!(app["isRunning"], true);
    assert!(app.get("aliases").is_none(), "the name is already the process name");
    assert_eq!(app["windows"].as_array().unwrap().len(), 1);
    assert_eq!(app.as_object().unwrap().len(), 4);
}

#[test]
fn a_label_shows_the_process_as_its_only_alias() {
    let (_, mut windows) = sample();
    let reply = windows.titled("Calculator", &request()).unwrap();
    let app = &reply["applications"][0];
    assert_eq!(
        app["displayName"], "Calculator",
        "also on the first lookup of a session"
    );
    assert_eq!(app["aliases"], json!(["ApplicationFrameHost"]));
}

#[test]
fn the_title_must_be_equal_and_a_missing_window_is_a_complete_answer() {
    let (_, mut windows) = sample();
    for title in ["draft", "Draft ", "Draf", "Drafts"] {
        let reply = windows.titled(title, &request()).unwrap();
        assert_eq!(reply["applications"], json!([]));
        assert_eq!(reply["windowTitle"], json!({"title":title,"complete":true}));
    }
    assert!(windows.records.is_empty(), "other windows are not even identified");
}

#[test]
fn two_equal_titles_are_ambiguous() {
    let (fake, mut windows) = sample();
    fake.window(41, 4, "Draft");
    fake.window(42, 4, "Draft");
    let reply = windows.titled("Draft", &request()).unwrap();
    assert_eq!(reply["windowTitle"]["complete"], false);
    assert_eq!(reply["applications"][0]["windows"].as_array().unwrap().len(), 2);
    assert_eq!(reply["stopReasons"], json!([]), "two matches prove it without a note");
}

#[test]
fn a_title_that_changes_between_the_two_reads_does_not_match() {
    let (fake, mut windows) = sample();
    let change = |desk: &mut system::fake::Desk| {
        desk.windows.get_mut(&Hwnd(40)).unwrap().title = Some(vec![65]);
    };
    fake.desk().after_caption = Some((Hwnd(40), 1, Box::new(change)));
    let reply = windows.titled("Draft", &request()).unwrap();
    assert_eq!(reply["applications"], json!([]));
    assert_eq!(reply["windowTitle"]["complete"], false);
    assert_eq!(reply["stopReasons"].as_array().unwrap().len(), 1);
}

#[test]
fn an_unreadable_title_matters_only_while_the_window_is_visible() {
    let (fake, mut windows) = sample();
    fake.change(Hwnd(60), |w| w.title = None);
    let reply = windows.titled("Draft", &request()).unwrap();
    assert_eq!(reply["applications"].as_array().unwrap().len(), 1);
    assert_eq!(reply["windowTitle"]["complete"], false);
    let hide = |desk: &mut system::fake::Desk| {
        desk.windows.get_mut(&Hwnd(60)).unwrap().visible = false;
    };
    fake.desk().after_caption = Some((Hwnd(60), 1, Box::new(hide)));
    let reply = windows.titled("Draft", &request()).unwrap();
    assert_eq!(reply["windowTitle"]["complete"], true);
}

#[test]
fn a_long_title_is_exact_and_a_cut_one_never_matches() {
    let (fake, mut windows) = desktop();
    fake.process(4, "notes");
    let exact = "a".repeat(4094);
    let window = fake.window(40, 4, &exact);
    let reply = windows.titled(&exact, &request()).unwrap();
    assert_eq!(reply["applications"].as_array().unwrap().len(), 1);
    // Windows returns at most 4095 units, so the rest of this title is unknown.
    fake.change(window, |w| w.title = Some(vec![97; 4095]));
    assert_eq!(windows.titled(&exact, &request()).unwrap()["applications"], json!([]));
    assert_eq!(
        refused(windows.titled(&"a".repeat(4095), &request())).code,
        Code::InvalidRequest
    );
    assert_eq!(refused(windows.titled("  ", &request())).code, Code::InvalidRequest);
    let reply = windows.catalogue("notes", &request()).unwrap();
    assert_eq!(reply["stopReasons"].as_array().unwrap().len(), 1);
}

#[test]
fn a_broken_title_is_shown_but_never_matched() {
    let (fake, mut windows) = desktop();
    fake.process(4, "notes");
    let window = fake.window(40, 4, "x");
    fake.change(window, |w| w.title = Some(vec![65, 0xd800]));
    let shown = windows.catalogue("notes", &request()).unwrap()["windows"][0]["window"]["title"].clone();
    assert_eq!(shown, "A\u{fffd}");
    let reply = windows.titled(shown.as_str().unwrap(), &request()).unwrap();
    assert_eq!(reply["applications"], json!([]));
}

#[test]
fn a_catalogue_row_has_every_field_the_client_checks() {
    let (fake, mut windows) = sample();
    fake.desk().front = Some(Hwnd(40));
    for name in [
        "Calculator",
        "CALCULATOR",
        "microsoft.calculator!app",
        "applicationframehost",
    ] {
        let reply = windows.catalogue(name, &request()).unwrap();
        assert_eq!(reply["kind"], "windowCatalogue");
        assert_eq!(reply["appName"], name);
        assert_eq!(reply["stopReasons"], json!([]));
        let [row] = &reply["windows"].as_array().unwrap()[..] else {
            panic!("{name}")
        };
        assert_eq!(row["appIsForeground"], false);
        let window = row["window"].as_object().unwrap();
        assert_eq!(window["title"], "Calculator");
        assert_eq!(
            (&window["kind"], &window["nativeWindow"]),
            (&json!("window"), &json!(true))
        );
        assert_eq!(window["accessibility"], false);
        for key in ["node", "parent"] {
            assert_eq!(window.get(key), Some(&Value::Null));
        }
    }
    assert_eq!(
        windows.catalogue("notes", &request()).unwrap()["windows"][0]["appIsForeground"],
        true
    );
    assert_eq!(windows.catalogue("service", &request()).unwrap()["windows"], json!([]));
    assert_eq!(refused(windows.catalogue(" ", &request())).code, Code::InvalidRequest);
}

#[test]
fn an_unknown_foreground_is_null_and_not_false() {
    let (fake, mut windows) = sample();
    assert!(windows.catalogue("notes", &request()).unwrap()["windows"][0]["appIsForeground"].is_null());
    // The foreground is an unlisted window of the same program.
    let child = fake.window(44, 4, "");
    fake.change(child, |w| w.visible = false);
    fake.desk().front = Some(child);
    assert!(windows.catalogue("notes", &request()).unwrap()["windows"][0]["appIsForeground"].is_null());
}

#[test]
fn both_queries_name_the_same_tokens_and_they_last() {
    let (_, mut windows) = sample();
    let titled = windows.titled("Calculator", &request()).unwrap();
    let first = windows.catalogue("Calculator", &request()).unwrap();
    let again = windows.catalogue("Calculator", &request()).unwrap();
    assert_eq!(first, again);
    let (app, row) = (&titled["applications"][0], &first["windows"][0]);
    assert_eq!(app["id"], row["selector"]);
    assert_eq!(app["windows"][0]["selector"], row["window"]["instance"]);
    assert_eq!(app["windows"][0]["window"], row["window"]["window"]);
    // A refused query does not end the session either.
    assert!(windows.titled(" ", &request()).is_err());
    assert_eq!(windows.catalogue("Calculator", &request()).unwrap(), first);
}

#[test]
fn a_reused_handle_gets_new_tokens_and_the_old_ones_stay_dead() {
    let (fake, mut windows) = sample();
    let before = windows.catalogue("notes", &request()).unwrap();
    let bound = binding(&before, 0);
    assert_eq!(windows.resolve(&bound).unwrap().hwnd(), Hwnd(40));
    fake.destroy(Hwnd(40));
    assert_eq!(refused(windows.resolve(&bound)).code, Code::StaleTarget);
    fake.window(40, 4, "Draft");
    assert_eq!(refused(windows.resolve(&bound)).code, Code::StaleTarget);
    let after = windows.catalogue("notes", &request()).unwrap();
    for key in ["instance", "window", "surface"] {
        assert_ne!(before["windows"][0]["window"][key], after["windows"][0]["window"][key]);
    }
    assert_eq!(refused(windows.resolve(&bound)).code, Code::StaleTarget);
    assert!(windows.resolve(&binding(&after, 0)).is_ok());
}

#[test]
fn a_binding_must_name_one_window_with_all_three_tokens() {
    let (_, mut windows) = sample();
    let notes = binding(&windows.catalogue("notes", &request()).unwrap(), 0);
    let other = binding(&windows.catalogue("Calculator", &request()).unwrap(), 0);
    let mixed = [
        Binding {
            instance: other.instance.clone(),
            ..notes.clone()
        },
        Binding {
            root: other.root.clone(),
            ..notes.clone()
        },
        Binding {
            surface: other.surface.clone(),
            ..notes.clone()
        },
        Binding {
            session: "t".into(),
            ..notes.clone()
        },
        Binding {
            surface: notes.root.clone(),
            ..notes.clone()
        },
    ];
    for bad in mixed {
        assert_eq!(refused(windows.resolve(&bad)).code, Code::StaleTarget);
    }
    // The picture is not part of the window.
    assert!(windows.resolve(&notes.with_capture("capture:1")).is_ok());
}

#[test]
fn a_new_application_id_moves_the_window_to_another_program() {
    let (fake, mut windows) = sample();
    let before = windows.catalogue("notes", &request()).unwrap()["windows"][0].clone();
    fake.change(Hwnd(40), |w| w.application_id = Some("Notes.Pro".into()));
    let after = windows.catalogue("Notes.Pro", &request()).unwrap()["windows"][0].clone();
    assert_ne!(before["selector"], after["selector"]);
    assert_eq!(before["window"], after["window"]);
    // An id that cannot be read any more changes nothing.
    fake.change(Hwnd(40), |w| w.application_id = None);
    let still = windows.catalogue("Notes.Pro", &request()).unwrap()["windows"][0].clone();
    assert_eq!(still, after);
}

#[test]
fn programs_are_told_apart_by_process_start_and_id() {
    let (fake, mut windows) = desktop();
    fake.process(4, "host");
    fake.process(5, "host");
    for (id, pid, app) in [
        (40, 4, Some("A")),
        (41, 4, Some("B")),
        (42, 4, Some("A")),
        (50, 5, None),
        (51, 5, None),
    ] {
        let window = fake.window(id, pid, "x");
        fake.change(window, |w| w.application_id = app.map(str::to_owned));
    }
    let reply = windows.running(&request()).unwrap();
    let names: Vec<_> = reply["applications"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| row["displayName"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["A", "B", "host"]);
}

#[test]
fn an_unidentified_window_blocks_a_name_and_not_a_title() {
    let (fake, mut windows) = sample();
    fake.window(90, 9, "Elevated");
    let titled = windows.titled("Draft", &request()).unwrap();
    assert_eq!(titled["windowTitle"]["complete"], true);
    let named = windows.catalogue("notes", &request()).unwrap();
    assert_eq!(named["windows"].as_array().unwrap().len(), 1);
    assert_eq!(named["stopReasons"].as_array().unwrap().len(), 1);
    // The same window under the requested title does matter.
    fake.window(91, 9, "Draft");
    let titled = windows.titled("Draft", &request()).unwrap();
    assert_eq!(titled["windowTitle"]["complete"], false);
    assert_eq!(titled["applications"].as_array().unwrap().len(), 1);
}

#[test]
fn an_unconfirmed_window_keeps_its_record_and_fails_the_query() {
    let (fake, mut windows) = sample();
    let bound = binding(&windows.catalogue("notes", &request()).unwrap(), 0);
    let process = fake.desk().processes.remove(&4).unwrap();
    assert_eq!(refused(windows.resolve(&bound)).code, Code::ObservationIncomplete);
    let reply = windows.catalogue("notes", &request()).unwrap();
    assert_eq!(reply["windows"], json!([]));
    assert_eq!(reply["stopReasons"].as_array().unwrap().len(), 1);
    fake.desk().processes.insert(4, process);
    assert!(windows.resolve(&bound).is_ok(), "the tokens survive a gap");
    fake.registry.set_active(false);
    assert_eq!(refused(windows.resolve(&bound)).code, Code::ObservationIncomplete);
    assert_eq!(
        windows.titled("Draft", &request()).unwrap()["windowTitle"]["complete"],
        false
    );
}

#[test]
fn a_matching_window_that_ends_in_the_middle_leaves_a_note() {
    let (fake, mut windows) = sample();
    let registry = fake.registry.clone();
    let end = move |desk: &mut system::fake::Desk| {
        desk.windows.remove(&Hwnd(40));
        registry.destroyed(Hwnd(40));
    };
    fake.desk().after_caption = Some((Hwnd(40), 1, Box::new(end)));
    let reply = windows.catalogue("notes", &request()).unwrap();
    assert_eq!(reply["windows"], json!([]));
    assert_eq!(reply["stopReasons"].as_array().unwrap().len(), 1);
    assert!(!windows.records.contains_key(&Hwnd(40)));
}

#[test]
fn shadows_and_cloaked_windows_are_left_out_and_a_silent_compositor_hides_nothing() {
    let (fake, mut windows) = sample();
    let twin = fake.window(41, 4, "Draft");
    for hide in [(|w| w.shadow = true) as fn(&mut system::fake::FakeWindow), |w| {
        w.shadow = false;
        w.cloaked = Some(true)
    }] {
        fake.change(twin, hide);
        assert_eq!(
            windows.titled("Draft", &request()).unwrap()["windowTitle"]["complete"],
            true
        );
    }
    fake.change(twin, |w| w.cloaked = None);
    assert_eq!(
        windows.titled("Draft", &request()).unwrap()["windowTitle"]["complete"],
        false
    );
}

#[test]
fn a_foreground_window_missing_from_the_list_comes_first() {
    let (fake, mut windows) = sample();
    fake.process(3, "StartMenu");
    let start = fake.window(30, 3, "Start");
    let inner = fake.window(31, 3, "");
    fake.change(inner, |w| w.root = start);
    {
        let mut desk = fake.desk();
        desk.order.retain(|hwnd| ![start, inner].contains(hwnd));
        desk.front = Some(inner);
    }
    let reply = windows.running(&request()).unwrap();
    assert_eq!(reply["applications"][0]["displayName"], "StartMenu");
    assert_eq!(
        windows.titled("Start", &request()).unwrap()["windowTitle"]["complete"],
        true
    );
}

#[test]
fn an_incomplete_list_is_said_to_be_incomplete() {
    let (fake, mut windows) = sample();
    fake.desk().incomplete = true;
    let titled = windows.titled("Draft", &request()).unwrap();
    assert_eq!(titled["windowTitle"]["complete"], false);
    for reply in [
        titled,
        windows.catalogue("notes", &request()).unwrap(),
        windows.running(&request()).unwrap(),
    ] {
        assert!(!reply["stopReasons"].as_array().unwrap().is_empty());
    }
}

#[test]
fn the_picker_gets_names_and_nothing_else() {
    let (_, mut windows) = sample();
    let reply = windows.running(&request()).unwrap();
    for key in ["scope", "path", "installation", "launchSelector", "windowTitle"] {
        assert!(reply.get(key).is_none(), "the picker refuses a reply with {key}");
    }
    let rows = reply["applications"].as_array().unwrap();
    assert_eq!(rows.len(), 2);
    for row in rows {
        let mut keys: Vec<_> = row.as_object().unwrap().keys().map(String::as_str).collect();
        keys.sort_unstable();
        assert_eq!(keys, ["displayName", "id", "isRunning"]);
    }
    let text = reply.to_string();
    assert!(
        text.contains("Calculator") && !text.contains("Draft"),
        "names, no titles"
    );
}

/// The shell answers after a second.
#[test]
fn a_task_does_not_wait_for_a_slow_shell_and_its_next_query_has_the_name() {
    let (fake, mut windows) = sample();
    let (open, gate) = std::sync::mpsc::channel();
    *fake.slow.lock().unwrap() = Some(gate);
    let begun = Instant::now();
    let shell = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_secs(1));
        open.send(()).unwrap();
        Instant::now()
    });
    let names = |reply: Value| {
        let rows = reply["applications"].as_array().unwrap().clone();
        rows.iter()
            .map(|row| row["displayName"].as_str().unwrap().to_owned())
            .collect::<Vec<_>>()
    };
    let first = names(windows.running_at_start(&request()).unwrap());
    let answered = Instant::now();
    assert_eq!(first, ["notes", "Microsoft.Calculator!App"]);
    assert!(
        answered - begun >= Duration::from_millis(180),
        "it gave the shell its time"
    );
    assert!(shell.join().unwrap() > answered);
    assert_eq!(names(windows.running(&request()).unwrap()), ["notes", "Calculator"]);
    assert_eq!(
        names(windows.running_at_start(&request()).unwrap()),
        ["notes", "Calculator"]
    );
}

/// The client's own decoder has the last word on the shape.
#[test]
fn the_picker_accepts_the_reply() {
    let (_, mut windows) = sample();
    let line = wire::reply("s", 2, windows.running(&request()));
    let names = crate::running_apps::picker::decode(&line, 2, "s");
    assert_eq!(names, Ok(Some(vec!["notes".to_owned(), "Calculator".to_owned()])));
}

#[test]
fn a_cancel_stops_every_query_at_its_next_step() {
    for step in 0..3 {
        for query in 0..3 {
            let (fake, mut windows) = sample();
            for id in 100..110 {
                fake.window(id, 4, "More");
            }
            let clock = Manual::new();
            let (request, cancel) = clock.request(Duration::from_secs(6));
            match step {
                0 => cancel.set(),
                1 => clock.advance(Duration::from_secs(6)),
                _ => {
                    let stop = cancel.clone();
                    let at = if query == 0 { Hwnd(40) } else { Hwnd(60) };
                    if query == 2 {
                        continue; // The picker reads no title to hook into.
                    }
                    fake.desk().after_caption = Some((at, 1, Box::new(move |_| stop.set())));
                }
            }
            let result = match query {
                0 => windows.titled("Draft", &request),
                1 => windows.catalogue("applicationframehost", &request),
                _ => windows.running(&request),
            };
            if (step, query) == (2, 1) {
                // The only match was already read. The caller checks once more.
                assert!(result.is_ok() && request.check().is_err());
                continue;
            }
            assert!(refused(result).stops(), "step {step}, query {query}");
        }
    }
}

#[test]
fn every_process_handle_is_closed_again() {
    let (fake, mut windows) = sample();
    windows.running(&request()).unwrap();
    windows.titled("Draft", &request()).unwrap();
    windows.catalogue("notes", &request()).unwrap();
    let desk = fake.desk();
    assert!(desk.opened > 0);
    assert_eq!(desk.open_handles, 0);
}

#[test]
fn a_late_label_serves_the_next_query_with_the_same_tokens() {
    let (fake, mut windows) = sample();
    let (open, gate) = std::sync::mpsc::channel();
    *fake.slow.lock().unwrap() = Some(gate);
    let first = windows.titled("Calculator", &request()).unwrap();
    assert_eq!(first["applications"][0]["displayName"], "Microsoft.Calculator!App");
    open.send(()).unwrap();
    let second = windows.titled("Calculator", &request()).unwrap();
    assert_eq!(second["applications"][0]["displayName"], "Calculator");
    assert_eq!(
        first["applications"][0]["windows"],
        second["applications"][0]["windows"]
    );
    assert_eq!(first["applications"][0]["id"], second["applications"][0]["id"]);
}

/// The person allows a name. Two programs that share it cannot be told apart.
#[test]
fn a_name_that_two_programs_share_is_refused_for_both() {
    let (fake, mut windows) = sample();
    fake.process(7, "impostor");
    let twin = fake.window(70, 7, "Other");
    fake.change(twin, |w| w.application_id = Some("Impostor.App".into()));
    fake.desk().labels.insert("Impostor.App".into(), "Calculator".into());
    for name in ["impostor", "ApplicationFrameHost"] {
        let reply = windows.catalogue(name, &request()).unwrap();
        assert_eq!(reply["windows"].as_array().unwrap().len(), 1);
        assert_eq!(reply["stopReasons"].as_array().unwrap().len(), 1, "{name}");
    }
    let reply = windows.catalogue("Calculator", &request()).unwrap();
    assert_eq!(reply["windows"].as_array().unwrap().len(), 2);
    // An unrelated program is not affected.
    assert_eq!(
        windows.catalogue("notes", &request()).unwrap()["stopReasons"],
        json!([])
    );
    // A program without an id can take the name with its executable.
    fake.change(twin, |w| w.application_id = Some("Other.App".into()));
    fake.process(9, "Calculator");
    fake.window(90, 9, "Third");
    let reply = windows.catalogue("ApplicationFrameHost", &request()).unwrap();
    assert_eq!(reply["stopReasons"].as_array().unwrap().len(), 1);
}

#[test]
fn several_windows_or_processes_of_one_program_share_its_name() {
    let (fake, mut windows) = sample();
    fake.process(7, "ApplicationFrameHost");
    let second = fake.window(70, 7, "Second");
    fake.change(second, |w| w.application_id = Some("Microsoft.Calculator!App".into()));
    fake.process(5, "Notes");
    fake.window(50, 5, "Third");
    for name in ["Calculator", "notes"] {
        let reply = windows.catalogue(name, &request()).unwrap();
        assert_eq!(reply["windows"].as_array().unwrap().len(), 2);
        assert_eq!(reply["stopReasons"], json!([]));
    }
}
