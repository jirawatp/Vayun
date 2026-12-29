//! What only a real Windows can show, with one of its own programs. It runs on
//! a hosted runner, see `testbed::real_input`. The other tests with real input
//! are in `input/wine.rs`, `stream/win32/tests.rs` and, through the app's own
//! code, `native_agent/desktop/driver/joined.rs`.
use super::{
    process::tests::Raw,
    testbed::{real_input, wine, Alone},
    DRIVER,
};
use serde_json::{json, Value};
use std::{
    path::PathBuf,
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};

/// Small programs with a few ordinary controls. Which of them there are
/// depends on the edition.
const PROGRAMS: [&str; 2] = ["charmap", "winver"];
const LONG: Duration = Duration::from_secs(30);

/// Ends the program that a test started, and no other one.
pub(crate) struct Started(Child);

impl Drop for Started {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// Starts the first of these programs of Windows that is there. Without one the
/// test says so, and `scripts/test-windows-desktop.ps1` knows which may.
pub(crate) fn start(names: &[&'static str]) -> Option<(&'static str, Started)> {
    let folder = PathBuf::from(std::env::var_os("SystemRoot").expect("a Windows folder")).join("System32");
    let file = |name: &str| folder.join(name).with_extension("exe");
    let Some(name) = names.iter().find(|name| file(name).is_file()) else {
        println!("SKIPPED: this Windows has none of {names:?}.");
        return None;
    };
    println!("reading {name}");
    let started = Command::new(file(name))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
    Some((name, Started(started.expect("a program of Windows"))))
}

struct Session {
    driver: Raw,
    name: Value,
    calls: u32,
}

impl Session {
    fn call(&mut self, method: &str, params: &Value) -> Value {
        self.calls += 1;
        self.driver.call(&self.name, self.calls, method, params)
    }

    fn nothing(&self) -> Value {
        json!({"session": self.name, "instance": null, "rootWindow": null, "surface": null, "node": null,
            "capture": null})
    }

    /// Opens a read of this target, asks one thing and closes the read again.
    fn ask(&mut self, target: &Value, method: &str, name: &str, value: &Value) -> Value {
        let intent = json!({"kind": "read", "parameters": {}});
        let begin = self.call("begin", &json!({"mode": "read", "target": target, "intent": intent}));
        let operation = &begin["result"]["operation"];
        assert!(operation.is_string(), "{}", begin["error"]);
        let mut params = json!({"operation": operation, "target": target});
        params[name] = value.clone();
        let reply = self.call(method, &params);
        self.call("finish", &json!({"operation": operation}));
        reply
    }
}

#[test]
fn a_program_of_windows_lists_its_controls() {
    if !real_input() {
        return;
    }
    if wine() {
        println!("SKIPPED: Wine has no complete UI Automation.");
        return;
    }
    let _alone = Alone::wait();
    let Some((program, _started)) = start(&PROGRAMS) else {
        return;
    };

    let mut driver = Raw::start(DRIVER);
    let hello = driver.hello();
    let mut session = Session {
        driver,
        name: hello["session"].clone(),
        calls: 0,
    };
    let end = Instant::now() + LONG;
    let nothing = session.nothing();
    let query = json!({"kind": "windowCatalogue", "appName": program});
    let window = loop {
        let reply = session.ask(&nothing, "inspect", "query", &query);
        let window = &reply["result"]["windows"][0]["window"];
        if window.is_object() {
            break window.clone();
        }
        assert!(Instant::now() < end, "no window: {}", reply["error"]);
        std::thread::sleep(Duration::from_millis(100));
    };
    let mut target = nothing;
    target["instance"] = window["instance"].clone();
    target["rootWindow"] = window["window"].clone();
    target["surface"] = window["surface"].clone();
    let limits = json!({"maxElements": 200, "maxDepth": 12, "maxText": 200, "offscreen": true});
    // The program may still be drawing its window.
    let elements = loop {
        let reply = session.ask(&target, "elements", "read", &limits);
        match reply["result"]["elements"].as_array() {
            Some(elements) if elements.len() > 2 => break elements.clone(),
            _ => assert!(Instant::now() < end, "too few controls: {}", reply["error"]),
        }
        std::thread::sleep(Duration::from_millis(200));
    };
    // Names depend on the language of Windows, so only the shape is checked.
    assert!(elements[0]["parent"].is_null());
    assert_eq!(elements[0]["name"], window["title"]);
    let usable = elements.iter().any(|element| {
        let named = element["name"].as_str().is_some_and(|name| !name.is_empty());
        let offers = element["actions"]
            .as_array()
            .is_some_and(|all| all.contains(&json!("invoke")));
        element["role"] == "button" && named && offers && element["rect"].is_array()
    });
    assert!(usable, "no button among {} controls", elements.len());
}
