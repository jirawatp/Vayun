use super::{record::Recorder, *};
use std::{collections::BTreeMap, path::Path};

#[test]
fn a_closed_door_lets_nothing_through_and_an_open_one_is_recorded() {
    assert!(Door::new(true).closed() && !Door::new(false).closed());
    for call in [Call::Focus, Call::Tree, Call::Object] {
        assert!(Door::Closed.pass(call).is_none());
        assert!(Door::Open.pass(call).is_some());
    }
    let recorder = Recorder::arm();
    assert!(Door::Open.pass(Call::Tree).is_none() && Door::Open.pass(Call::Focus).is_none());
    // What does not happen is not a call.
    assert!(Door::Closed.pass(Call::Object).is_none());
    assert_eq!(recorder.calls(), [Call::Tree, Call::Focus]);
    assert_eq!(recorder.calls(), []);
    drop(recorder);
    assert!(Door::Open.pass(Call::Object).is_some());
}

/// Every name with which Windows reaches the accessibility interfaces of
/// another program, or the text in one of its controls.
const NAMES: [&str; 22] = [
    "UIAutomation",
    "IRawElementProvider",
    "UiaNode",
    "UiaGet",
    "UiaFind",
    "UiaClients",
    "WM_GETOBJECT",
    "AccessibleObjectFrom",
    "AccessibleChildren",
    "ObjectFromLresult",
    "IAccessible",
    "oleacc",
    "AccNotify",
    "SPI_SETSCREENREADER",
    "WM_GETTEXT",
    "EM_GETLINE",
    "EM_GETSELTEXT",
    "EM_GETTEXTRANGE",
    "LB_GETTEXT",
    "CB_GETLBTEXT",
    "LVM_GETITEM",
    "InternalGetWindowText",
];

/// The files that may name them, and which. The first two hold every call,
/// behind a `Pass`. `pair.rs` sends one message to a covered window only.
const KNOWN: [(&str, &[&str]); 5] = [
    ("desktop_driver/elements/uia.rs", &["UIAutomation"]),
    ("native_agent/desktop/win32.rs", &["UIAutomation"]),
    ("desktop_driver/directed/pair.rs", &["WM_GETOBJECT"]),
    ("desktop_driver/directed/system.rs", &["WM_GETOBJECT"]),
    // The window of a test counts how often it is asked.
    ("desktop_driver/testbed.rs", &["WM_GETOBJECT"]),
];

fn sources(folder: &Path, root: &Path, found: &mut BTreeMap<String, String>) {
    for entry in std::fs::read_dir(folder).unwrap().map(|entry| entry.unwrap().path()) {
        if entry.is_dir() {
            sources(&entry, root, found);
        } else if entry.extension().is_some_and(|end| end == "rs") {
            let name = entry.strip_prefix(root).unwrap().to_str().unwrap().replace('\\', "/");
            found.insert(name, std::fs::read_to_string(&entry).unwrap());
        }
    }
}

/// What a line says before a comment.
fn code(text: &str) -> String {
    let lines = text.lines().map(|line| line.split("//").next().unwrap());
    lines.collect::<Vec<_>>().join("\n")
}

/// The door is worth nothing if a call finds another way out of the program.
#[test]
fn no_other_file_can_make_such_a_call() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = BTreeMap::new();
    sources(&root, &root, &mut files);
    assert!(files.len() > 100);
    files.remove("accessibility/tests.rs").unwrap();
    let mut found = BTreeMap::<String, Vec<&str>>::new();
    for (file, text) in &files {
        let code = code(text);
        for name in NAMES {
            if code.contains(name) {
                found.entry(file.clone()).or_default().push(name);
            }
        }
    }
    let known = KNOWN.map(|(file, names)| (file.to_owned(), names.to_vec()));
    assert_eq!(found, known.into());

    // One way in for each kind: the function that starts it takes the pass.
    let count = |file: &str, what: &str| code(&files[file]).matches(what).count();
    assert_eq!(
        count("native_agent/desktop/win32.rs", "CoCreateInstance(&CUIAutomation"),
        1
    );
    assert_eq!(
        count("native_agent/desktop/win32.rs", "fn accessible_password(_: Pass)"),
        1
    );
    assert_eq!(count("desktop_driver/directed/pair.rs", "ask(WM_GETOBJECT"), 1);
    assert_eq!(
        count(
            "desktop_driver/directed/pair.rs",
            "door.pass(Call::Object).is_some_and(object)"
        ),
        1
    );
    // The thread that calls UI Automation gets its work in one place.
    assert_eq!(count("desktop_driver/elements/worker.rs", "open()"), 1);
    assert_eq!(count("desktop_driver/elements/worker.rs", "_: Pass,"), 1);
    let users = files.iter().filter(|(_, text)| code(text).contains("uia::open"));
    let users: Vec<_> = users.map(|(file, _)| file.as_str()).collect();
    assert_eq!(
        users,
        ["desktop_driver/elements/mod.rs", "desktop_driver/elements/planted.rs"]
    );
}
