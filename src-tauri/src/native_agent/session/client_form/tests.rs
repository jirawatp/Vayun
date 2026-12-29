use super::*;
use crate::native_agent::{background_drive, Message, TEXT_HANDOFF};

const LOCAL: &str = "ollama/offline-check";
const HOSTED: &str = "openai/offline-check";

type Worker = Engine<Box<dyn Fn(String)>>;

/// A worker of an MCP client, as `Backend` sets it up. `lists`: its model gets the text of a window.
fn worker(args: &[&str], model: &str, lists: bool) -> Worker {
    let launch = Invocation {
        program: Default::default(),
        cwd: "absent".into(),
        args: std::iter::once(&"--native-agent")
            .chain(args)
            .map(|arg| (*arg).to_owned())
            .collect(),
        env: crate::model_ref::ModelRef::parse(model).unwrap().env().into(),
    };
    let mut engine: Worker = Engine::new(launch, |_| {});
    engine.scrubber = std::sync::LazyLock::new(Scrubber::fixture);
    engine.key_available = |_| true;
    engine.text_handoff = args[0] == TEXT_HANDOFF;
    engine.visual_handoff = args[0] == "--local-visual";
    engine.background_handoff = background_drive::handoff(&engine.invocation);
    engine.lists = lists;
    engine
}

fn sighted() -> [(&'static [&'static str], &'static str, bool); 4] {
    use crate::native_agent::hosted::{CONTROLS, PICTURES};
    [
        (&["--local-visual"], LOCAL, false),
        (&[TEXT_HANDOFF], LOCAL, true),
        (&["--cloud-handoff", PICTURES], HOSTED, false),
        (&["--cloud-handoff", CONTROLS], HOSTED, false),
    ]
}

/// Through the watch on the person's hands, as every command.
fn send(engine: &mut Worker, mut command: Value) -> Task {
    command["dir"] = json!("command");
    command["task"] = json!("t");
    command["ui"] = json!(["confirm_picture"]);
    let cancelled = Arc::new(AtomicBool::new(false));
    input_monitor::Monitor::new(&engine.invocation).accept(engine, Message { command, cancelled });
    engine.task.take().expect("a question")
}

fn started(engine: &mut Worker, mode: &str) -> Task {
    send(engine, json!({"type":"start","text":"Save it","mode":mode}))
}

fn step(kind: &str, more: Value) -> Approval {
    let mut data = json!({"version":1,"kind":kind,"app":"Notes"});
    data.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
    Approval::Operation(Operation {
        stream: None,
        id: None,
        data,
        title: "Synthetic".into(),
        code: "synthetic".into(),
    })
}

/// What `remote/forms.rs` goes by.
fn stays(task: &Task) -> bool {
    task.waiting.as_ref().unwrap().id.starts_with("native-private-")
}

#[test]
fn a_client_may_be_asked_whatever_holds_no_words_of_a_window() {
    for (args, model, lists) in sighted() {
        let mut engine = worker(args, model, lists);
        let mut task = started(&mut engine, "act");
        assert!(!stays(&task), "{args:?}");
        let question = &task.waiting.as_ref().unwrap().question;
        assert!(question.contains(SOME), "{args:?}: {question}");
        for (kind, more, here) in [
            (READ, json!({"view":"image"}), false),
            (LIST, json!({}), false),
            (reach::OPEN, json!({}), false),
            (reach::FRONT, json!({}), false),
            ("click", json!({"x":3,"y":4}), false),
            ("double_click", json!({"x":3,"y":4}), false),
            ("right_click", json!({"x":3,"y":4}), false),
            ("drag", json!({"x":3,"y":4,"end_x":5,"end_y":6}), false),
            ("scroll", json!({"direction":"down"}), false),
            ("key", json!({"text":"ctrl+s"}), false),
            // Copied from a window, or named by one.
            ("type", json!({"text":"From a letter"}), true),
            ("paste", json!({"text":"From a letter"}), true),
            ("click", json!({"element":3}), true),
            ("scroll", json!({"element":3,"direction":"down"}), true),
            ("a_later_kind", json!({}), true),
        ] {
            assert!(engine.ask(&mut task, step(kind, more), "Synthetic?".into()));
            assert_eq!(stays(&task), here, "{args:?} {kind}");
            // Here the panel shows the whole question before a yes counts, as it did.
            let id = &task.waiting.as_ref().unwrap().id;
            assert!(here || id.starts_with("native-visual-"), "{args:?} {kind}: {id}");
        }
    }
}

/// Before a look the model has read nothing. Afterwards only a name that the client or the person knows goes there.
#[test]
fn a_client_is_told_no_name_of_an_app_that_could_be_copied_from_a_window() {
    for (args, model, lists) in sighted() {
        let mut engine = worker(args, model, lists);
        let mut task = send(
            &mut engine,
            json!({"type":"start","text":"Copy it from mail to Notes","mode":"act"}),
        );
        for (looked, app, here) in [
            (false, "Calendar", false),
            (true, "Calendar", true),
            (true, "Mail", false),
            (true, "Notes", false),
            (true, "msedge", false),
        ] {
            if looked {
                task.saw("msedge");
            }
            for kind in [READ, reach::OPEN, reach::FRONT] {
                assert!(engine.ask(&mut task, step(kind, json!({"app":app})), "Synthetic?".into()));
                assert_eq!(stays(&task), here, "{args:?} {kind} {app}");
            }
        }
        assert_eq!(task.looked_at, ["msedge"]);
    }
}

/// One yes to a guide covers the looks that follow. The dry run asks for one look, like any other task.
#[test]
fn the_looks_of_a_guide_are_answered_here_and_the_one_of_a_dry_run_may_go_to_the_client() {
    use crate::native_agent::hosted::{CONTROLS, DRY, GUIDE, PICTURES};
    for (args, model, lists, mode) in [
        (&["--cloud-handoff", GUIDE, PICTURES][..], HOSTED, false, "guide"),
        (&["--cloud-handoff", GUIDE, CONTROLS], HOSTED, false, "guide"),
        (&[TEXT_HANDOFF], LOCAL, true, "guide"),
        (&["--cloud-handoff", DRY, PICTURES], HOSTED, false, "dry"),
    ] {
        let mut engine = worker(args, model, lists);
        let mut task = started(&mut engine, mode);
        assert!(!stays(&task), "{args:?}: the model is named to the client");
        assert!(engine.ask(&mut task, step(READ, json!({})), "Synthetic?".into()));
        assert_eq!(stays(&task), mode == "guide", "{args:?}");
    }
}

#[test]
fn private_mode_a_covered_window_a_change_and_the_bar_keep_every_question_here() {
    for (args, model, lists) in sighted() {
        for case in ["private", "bar", "changed"] {
            let mut engine = worker(args, model, lists);
            let mut task = started(&mut engine, "act");
            match case {
                "private" => engine.one_app = Some("Notes".into()),
                "bar" => {
                    // The same model for the person at the bar. Nobody else is asked.
                    engine.text_handoff = false;
                    engine.visual_handoff = false;
                    engine.invocation.args[1] = match args[0] {
                        "--cloud-handoff" => "--cloud-bar",
                        "--local-visual" => continue,
                        _ => "--local-act",
                    }
                    .into();
                    engine.local_bar = Some(Arc::new(|_: &Value| true));
                }
                _ => {
                    engine.task = Some(task);
                    task = send(
                        &mut engine,
                        json!({"type":"follow_up","text":"Not in Mail","steer":true}),
                    );
                    assert!(stays(&task));
                    let question = &task.waiting.as_ref().unwrap().question;
                    assert!(question.contains("Not in Mail") && !question.contains(SOME));
                }
            }
            for (kind, more) in [(READ, json!({})), ("click", json!({"x":3,"y":4}))] {
                assert!(engine.ask(&mut task, step(kind, more), "Synthetic?".into()));
                assert!(stays(&task), "{args:?} {case} {kind}");
            }
        }
    }
    for (flag, lists) in [
        (background_drive::HANDOFF, false),
        (background_drive::HANDOFF, true),
        (background_drive::HANDOFF_MULTI_EDITOR, false),
    ] {
        let mut engine = worker(&[flag], LOCAL, lists);
        let task = started(&mut engine, "act");
        assert!(stays(&task), "{flag}");
        assert!(!task.waiting.as_ref().unwrap().question.contains("Client forms"));
    }
}

/// A model with captions has read no window. All it writes is its own.
#[test]
fn a_model_that_sees_nothing_keeps_its_rule_and_its_question_says_so() {
    for (mode, says) in [("act", true), ("guide", false), ("dry", false)] {
        let args: &[&str] = match mode {
            "act" => &["--cloud-handoff"],
            "guide" => &["--cloud-handoff", crate::native_agent::hosted::GUIDE],
            _ => &["--cloud-handoff", crate::native_agent::hosted::DRY],
        };
        let mut engine = worker(args, HOSTED, false);
        let mut task = started(&mut engine, mode);
        assert!(!stays(&task));
        assert_eq!(task.waiting.as_ref().unwrap().question.contains(TYPED), says, "{mode}");
        if says {
            assert!(engine.ask(&mut task, step("type", json!({"text":"Its own"})), "Synthetic?".into()));
            assert!(!stays(&task));
        }
    }
}
