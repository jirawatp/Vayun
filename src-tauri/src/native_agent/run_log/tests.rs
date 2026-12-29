use super::*;
use tempfile::TempDir;

const SECRET: &str = "my secret words";

fn at(seconds: u64) -> SystemTime {
    SystemTime::UNIX_EPOCH + Duration::from_secs(seconds)
}

fn put(folder: &TempDir, name: &str, modified: SystemTime) {
    let file = File::create(folder.path().join(name)).unwrap();
    file.set_modified(modified).unwrap();
}

fn names(folder: &TempDir) -> Vec<String> {
    let entries = fs::read_dir(folder.path()).unwrap();
    let mut names: Vec<_> = entries
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    names
}

/// The lines of the one log in the folder.
fn lines(folder: &TempDir) -> Vec<Value> {
    let [name] = &names(folder)[..] else { panic!("one log") };
    assert!(own(name), "{name}");
    let text = fs::read_to_string(folder.path().join(name)).unwrap();
    text.lines().map(|line| serde_json::from_str(line).unwrap()).collect()
}

fn kinds(lines: &[Value]) -> Vec<&str> {
    lines.iter().map(|line| line["event"].as_str().unwrap()).collect()
}

fn chosen(folder: Option<&str>, policy: bool) -> Option<PathBuf> {
    super::folder(|name| match name {
        "VAYUN_RUN_LOGS" => folder.map(Into::into),
        "VAYUN_TASK_POLICY" => policy.then(|| "{}".into()),
        _ => panic!("{name} decides nothing here"),
    })
}

#[test]
fn only_a_named_folder_turns_the_log_on() {
    assert_eq!(chosen(None, false), None);
    for off in ["", " ", "off", "OFF", "0", "no", "false", " off "] {
        assert_eq!(chosen(Some(off), false), None, "{off:?}");
    }
    assert_eq!(chosen(Some(" runs "), false), Some("runs".into()));
    // A task policy keeps no timing logs (docs/task-policy.md).
    assert_eq!(chosen(Some("runs"), true), None);
    let home = dirs::home_dir().unwrap();
    assert_eq!(chosen(Some("~"), false), Some(home.join("")));
    assert_eq!(chosen(Some("~/runs"), false), Some(home.join("runs")));
    assert_eq!(chosen(Some("~runs"), false), Some("~runs".into()));
}

#[test]
fn each_mark_is_one_line_timed_from_the_start() {
    let folder = tempfile::tempdir().unwrap();
    let log = RunLog::start(Some(&folder.path().join("made/for it")));
    log.received("Zwölf Wörter", "chosen-model");
    let inner = folder.path().join("made/for it");
    let [file] = &fs::read_dir(&inner)
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect::<Vec<_>>()[..]
    else {
        panic!("one log")
    };
    let first: Value = serde_json::from_str(fs::read_to_string(file).unwrap().trim_end()).unwrap();
    assert!(first["t_ms"].as_f64().unwrap() < 60_000.0, "{first}");
    assert_eq!(
        first,
        json!({"event":"task_received","t_ms":first["t_ms"],"query_len":12,"model":"chosen-model"})
    );
    // A call is written when it is over, with the time it was sent at.
    let sent = Instant::now();
    log.model_call(sent, Duration::from_millis(250));
    let text = fs::read_to_string(file).unwrap();
    let call: Vec<Value> = text
        .lines()
        .skip(1)
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    let time = call[0]["t_ms"].as_f64().unwrap();
    assert_eq!(call[0], json!({"event":"model_call_started","t_ms":time,"n":1}));
    let ended = call[1]["t_ms"].as_f64().unwrap();
    assert_eq!(
        call[1],
        json!({"event":"model_call_ended","t_ms":ended,"n":1,"ms":250.0})
    );
    assert!((ended - time - 250.0).abs() < 0.3, "{time} {ended}");
}

#[test]
fn only_the_latest_logs_are_kept() {
    let folder = tempfile::tempdir().unwrap();
    for n in 0..5 {
        put(&folder, &format!("20261201-10000{n}-42-00000{n}.jsonl"), at(1000 + n));
    }
    put(&folder, "notes.txt", at(1));
    // Within a week of them, so only the number counts.
    let log = RunLog::start_with(Some(folder.path()), 3, at(8 * 24 * 3600 - 24 * 3600));
    let kept = names(&folder);
    assert_eq!(kept.len(), 4, "{kept:?}");
    assert_eq!(
        kept[..2],
        ["20261201-100003-42-000003.jsonl", "20261201-100004-42-000004.jsonl"]
    );
    assert!(own(&kept[2]) && kept[3] == "notes.txt", "{kept:?}");
    drop(log);
}

#[test]
fn logs_are_kept_for_seven_days_and_not_by_count() {
    let folder = tempfile::tempdir().unwrap();
    let now = at(10_000_000);
    for n in 0..30 {
        let name = format!("20261221-1000{n:02}-42-0000{n:02}.jsonl");
        put(&folder, &name, now - Duration::from_secs(3600 + n));
    }
    let old = "20261201-100000-42-000099.jsonl";
    put(&folder, old, now - MAX_AGE - Duration::from_secs(1));
    let _log = RunLog::start_with(Some(folder.path()), KEEP, now);
    let kept = names(&folder);
    assert!(kept.len() == 31 && !kept.iter().any(|name| name == old), "{kept:?}");
}

#[test]
fn nothing_else_in_the_folder_is_ever_removed() {
    let folder = tempfile::tempdir().unwrap();
    let others = [
        "data-1.jsonl",
        "20261201-100000-42.jsonl",
        "20261201-100000-42-00001.jsonl",
        "20261201-100000-4x-000001.jsonl",
        "20261201-100000--000001.jsonl",
        "20261201-100000-42-000001.jsonl.bak",
        "copy-20261201-100000-42-000001.jsonl",
    ];
    for name in others {
        put(&folder, name, at(1000));
    }
    let directory = "20261201-100000-42-000001.jsonl";
    fs::create_dir(folder.path().join(directory)).unwrap();
    let _log = RunLog::start_with(Some(folder.path()), 1, SystemTime::now());
    let kept = names(&folder);
    assert_eq!(kept.len(), others.len() + 2, "{kept:?}");
    assert!(others
        .iter()
        .chain([&directory])
        .all(|name| kept.iter().any(|kept| kept == name)));
}

#[test]
fn a_folder_that_cannot_be_written_fails_nothing() {
    let folder = tempfile::tempdir().unwrap();
    put(&folder, "file", at(1000));
    let blocked = folder.path().join("file");
    for log in [
        RunLog::start(Some(&blocked)),
        RunLog::start(Some(&blocked.join("runs"))),
        RunLog::start(None),
        RunLog::default(),
    ] {
        assert!(log.0.borrow().is_none());
        log.received("Read Notes", "model");
        log.step("click", None, false);
        log.told("done", None);
    }
    assert_eq!(names(&folder), ["file"]);
}

#[test]
fn a_task_leaves_its_steps_pauses_and_end() {
    let folder = tempfile::tempdir().unwrap();
    let log = RunLog::start(Some(folder.path()));
    log.received("Read Notes", "model");
    log.told("confirm", None);
    log.step("read", None, false);
    log.told("step", None); // the step's own event does not end it
    log.told("thinking", None);
    log.told("thinking", None);
    log.told("paused", Some("voice"));
    log.told("paused", Some("voice")); // told again with a reason
    log.told("paused", Some("user_input"));
    log.pressed_resume();
    log.told("resumed", None);
    log.told("resumed", None);
    log.told("paused", Some("voice_soft"));
    log.told("resumed", None);
    log.steered(SECRET);
    log.step("click", None, false);
    log.told("done", None);
    log.told("failed", None);
    log.steered("too late");
    drop(log);
    let lines = lines(&folder);
    assert_eq!(
        kinds(&lines),
        [
            "task_received",
            "tool_call",
            "paused",
            "paused",
            "resumed",
            "paused",
            "resumed",
            "steered",
            "tool_call",
            "run_ended"
        ]
    );
    let by: Vec<_> = lines.iter().filter_map(|line| line["by"].as_str()).collect();
    assert_eq!(by, ["voice", "user_input", "resume_button", "voice_soft", "voice"]);
    assert_eq!(lines[7]["text_len"], SECRET.len());
    assert_eq!(
        (&lines[1]["name"], &lines[8]["name"]),
        (&json!("read"), &json!("click"))
    );
    assert_eq!(lines[9]["result"], "answered");
    let times: Vec<_> = lines.iter().map(|line| line["t_ms"].as_f64().unwrap()).collect();
    assert!(times.is_sorted(), "{times:?}");
}

#[test]
fn a_task_ends_as_the_overlay_was_told_or_as_stopped_with_its_worker() {
    for (told, result) in [
        (Some("done"), "answered"),
        (Some("stopped"), "stopped"),
        (Some("failed"), "failed"),
        (None, "stopped"),
    ] {
        let folder = tempfile::tempdir().unwrap();
        let log = RunLog::start(Some(folder.path()));
        if let Some(kind) = told {
            log.told(kind, None);
        }
        drop(log);
        let lines = lines(&folder);
        assert_eq!(kinds(&lines), ["run_ended"]);
        assert_eq!(lines[0]["result"], result);
    }
}

#[test]
fn a_checked_plan_is_one_line_with_typed_text_by_its_length_only() {
    let folder = tempfile::tempdir().unwrap();
    let log = RunLog::start(Some(folder.path()));
    let took = |kind: &str, text: Option<&str>, planned| {
        log.step(kind, text, planned);
        std::thread::sleep(Duration::from_millis(20));
        log.told("confirm", None);
    };
    took("read", None, true); // the controls before the first step
    took("click", None, true);
    took("read", None, true);
    took("type", Some(SECRET), true);
    took("read", None, true);
    took("read", None, true); // after a wait
    log.model_call(Instant::now(), Duration::from_millis(1));
    took("click", None, false);
    log.told("done", None);
    let lines = lines(&folder);
    let plan = lines.iter().position(|line| line["event"] == "plan").unwrap();
    // Before the model is asked again, and once.
    assert_eq!(
        kinds(&lines)[plan + 1..],
        ["model_call_started", "model_call_ended", "tool_call", "run_ended"]
    );
    assert_eq!(kinds(&lines)[..plan], ["tool_call"; 6]);
    let plan = &lines[plan];
    let ms = |value: &Value| value.as_f64().unwrap();
    let [click, typed] = &plan["steps"].as_array().unwrap()[..] else {
        panic!("{plan}")
    };
    assert_eq!((&click["kind"], &typed["kind"]), (&json!("click"), &json!("type")));
    assert!(ms(&plan["before"]["tree_ms"]) >= 20.0, "{plan}");
    assert!(
        ms(&click["execute_ms"]) >= 20.0 && ms(&click["check_ms"]) >= 20.0,
        "{plan}"
    );
    assert!(
        ms(&typed["execute_ms"]) >= 20.0 && ms(&typed["check_ms"]) >= 40.0,
        "{plan}"
    );
    assert_eq!(typed["text_len"], SECRET.len());
    assert!(click.get("text_len").is_none());
    assert!(!lines.iter().any(|line| line.to_string().contains("secret")));
}

#[test]
fn no_words_pass_for_a_name() {
    let folder = tempfile::tempdir().unwrap();
    let log = RunLog::start(Some(folder.path()));
    log.received(SECRET, SECRET);
    for kind in [SECRET, "", "Secret", &"x".repeat(300)] {
        log.step(kind, None, false);
    }
    drop(log);
    let lines = lines(&folder);
    assert_eq!(lines[0]["model"], "unknown");
    let named: Vec<_> = lines.iter().filter_map(|line| line["name"].as_str()).collect();
    assert_eq!(named, ["step"; 4]);
    assert!(!lines.iter().any(|line| line.to_string().contains("ecret")));
}

#[test]
fn a_log_is_bounded_and_still_says_how_it_ended() {
    let folder = tempfile::tempdir().unwrap();
    let log = RunLog::start(Some(folder.path()));
    for _ in 0..MAX_LINES + 5 {
        log.steered("on");
    }
    log.told("done", None);
    let lines = lines(&folder);
    assert_eq!(lines.len(), MAX_LINES + 1);
    assert_eq!(lines[MAX_LINES]["result"], "answered");
}

#[cfg(unix)]
#[test]
fn only_the_person_can_read_it() {
    use std::os::unix::fs::PermissionsExt;
    let folder = tempfile::tempdir().unwrap();
    let runs = folder.path().join("runs");
    let _log = RunLog::start(Some(&runs));
    let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(&runs), 0o700);
    let file = fs::read_dir(&runs).unwrap().next().unwrap().unwrap();
    assert_eq!(mode(&file.path()), 0o600);
}
