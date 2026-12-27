//! The Private mode picker needs display names, never an input-capable
//! session, an application launch, a screenshot or a window title.
use serde_json::Value;
use std::{
    collections::HashSet,
    path::Path,
    sync::Mutex,
    time::{Duration, Instant},
};

const BAD_REPLY: &str = "Couldn't read the list of running apps.";
const BUSY: &str = "The app list was just requested. Try again in a few seconds.";
const COOLDOWN: Duration = Duration::from_secs(5);

static LAST_REQUEST: Mutex<Option<Instant>> = Mutex::new(None);

fn throttled<T>(
    last: &Mutex<Option<Instant>>,
    now: Instant,
    read: impl FnOnce() -> Result<T, &'static str>,
) -> Result<T, &'static str> {
    // Do not queue more driver launches, including after a failed request.
    // No application names are kept after the picker closes.
    let mut guard = last.try_lock().map_err(|_| BUSY)?;
    if guard.is_some_and(|then| now.saturating_duration_since(then) < COOLDOWN) {
        return Err(BUSY);
    }
    *guard = Some(now);
    read()
}

pub(super) fn list(dir: &Path) -> Result<Vec<String>, String> {
    throttled(&LAST_REQUEST, Instant::now(), || {
        let (session, reply) = crate::native_agent::running_applications(dir)?;
        names(&session, &reply)
    })
    .map_err(String::from)
}

fn identity(value: &Value) -> Result<&str, &'static str> {
    value
        .as_str()
        .filter(|s| !s.trim().is_empty() && s.len() <= 4096 && !s.contains(['\0', '\r', '\n']))
        .ok_or(BAD_REPLY)
}

fn names(session: &str, reply: &Value) -> Result<Vec<String>, &'static str> {
    if session.is_empty()
        || reply["session"] != session
        || reply["platform"] != "windows"
        || reply["kind"] != "applications"
        || ["scope", "path", "installation", "launchSelector", "windowTitle"]
            .iter()
            .any(|k| reply.get(*k).is_some())
    {
        return Err(BAD_REPLY);
    }
    let items = reply["applications"].as_array().ok_or(BAD_REPLY)?;
    let stops = reply["stopReasons"].as_array().ok_or(BAD_REPLY)?;
    if items.len() > 4096 || stops.len() > 128 || (items.is_empty() && !stops.is_empty()) {
        return Err(BAD_REPLY);
    }
    let mut ids = HashSet::with_capacity(items.len());
    let mut seen = HashSet::new();
    let mut result = Vec::new();
    for item in items {
        if !ids.insert(identity(&item["id"])?) {
            return Err(BAD_REPLY);
        }
        let running = item["isRunning"].as_bool().ok_or(BAD_REPLY)?;
        let name = identity(&item["displayName"])?;
        if running && seen.insert(name) {
            result.push(name.to_owned());
        }
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn sample() -> Value {
        json!({"session":"s","platform":"windows","kind":"applications","stopReasons":[],"applications":[
            {"id":"a","displayName":"Notes","isRunning":true,"aliases":["Alias"],"windowSummary":{"titles":["not shared"]}},
            {"id":"b","displayName":"Mail","isRunning":false},
            {"id":"c","displayName":"สมุด","isRunning":true},
            {"id":"d","displayName":"Notes","isRunning":true},
            {"id":"e","displayName":"notes","isRunning":true}
        ]})
    }

    #[test]
    fn returns_running_names_once_in_original_order_without_private_details() {
        assert_eq!(names("s", &sample()).unwrap(), ["Notes", "สมุด", "notes"]);
        let mut reply = sample();
        reply["applications"] = json!([]);
        assert!(names("s", &reply).unwrap().is_empty());
        reply["stopReasons"] = json!(["incomplete"]);
        assert_eq!(names("s", &reply), Err(BAD_REPLY));
    }

    #[test]
    fn refuses_foreign_or_ambiguous_catalogues_and_never_echoes_a_bad_name() {
        for (key, invalid) in [
            ("platform", json!("linux")),
            ("session", json!("other")),
            ("kind", json!("windowCatalogue")),
            ("scope", json!("runningWindows")),
            ("windowTitle", json!({})),
            ("stopReasons", Value::Null),
        ] {
            let mut v = sample();
            v[key] = invalid;
            assert_eq!(names("s", &v), Err(BAD_REPLY));
        }
        for (key, invalid) in [
            ("id", json!("a")),
            ("isRunning", json!("true")),
            ("displayName", json!("bad\nname")),
        ] {
            let mut v = sample();
            v["applications"][1][key] = invalid;
            assert_eq!(names("s", &v), Err(BAD_REPLY));
        }
    }

    #[test]
    fn clicks_during_discovery_and_after_a_failure_do_not_spawn_more_helpers() {
        let last = Mutex::new(None);
        let now = Instant::now();
        let repeat = || throttled::<()>(&last, now, || panic!("duplicate driver"));
        assert_eq!(
            throttled::<()>(&last, now, || {
                assert_eq!(repeat(), Err(BUSY));
                Err(BAD_REPLY)
            }),
            Err(BAD_REPLY)
        );
        assert_eq!(repeat(), Err(BUSY));
        assert!(throttled(&last, now + COOLDOWN, || Ok(())).is_ok());
    }
}

/// This test consumes only a generated catalogue on stdin. It never opens
/// the Windows driver or enumerates the user's windows.
#[cfg(test)]
#[test]
#[ignore = "run via qa/bench_picker.py under the Windows resource guard"]
fn measure_offline_picker() {
    use std::io::{self, BufRead, Write};
    println!("PICKER_READY");
    io::stdout().flush().unwrap();
    let mut input = io::stdin().lock();
    let mut data = String::new();
    input.read_line(&mut data).unwrap();
    assert!(data.len() < 128 * 1024);
    if std::env::var("VAYUN_PICKER_REFERENCE").as_deref() == Ok("1") {
        // Same loaded Rust host, plus the old per-request child. The Python
        // script uses the checkout name filter only. It never loads the driver.
        use std::os::windows::process::CommandExt;
        use std::process::{Command, Stdio};
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("target/release/bridge");
        let mut cmd = Command::new(dir.join("runtime/python.exe"));
        cmd.env_clear().creation_flags(0x0800_0000);
        for key in [
            "SYSTEMROOT",
            "WINDIR",
            "SYSTEMDRIVE",
            "TEMP",
            "TMP",
            "USERPROFILE",
            "APPDATA",
            "LOCALAPPDATA",
        ] {
            if let Some(value) = std::env::var_os(key) {
                cmd.env(key, value);
            }
        }
        let mut child = cmd
            .args(["-I", "-B", "-c", include_str!("../../../qa/picker_reference.py")])
            .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("../bridge"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut send = child.stdin.take().unwrap();
        let mut recv = io::BufReader::new(child.stdout.take().unwrap());
        send.write_all(data.as_bytes()).unwrap();
        for _ in 0..2 {
            let mut response = String::new();
            recv.read_line(&mut response).unwrap();
            assert!(response.starts_with("PICKER_RESULT "));
            print!("{response}");
            io::stdout().flush().unwrap();
            let mut ack = String::new();
            input.read_line(&mut ack).unwrap();
            assert_eq!(ack.trim(), "next");
            send.write_all(b"next\n").unwrap();
        }
        assert!(child.wait().unwrap().success());
        return;
    }
    for count in [1, 31] {
        let mut times = Vec::new();
        let mut result = Vec::new();
        for _ in 0..count {
            let t = Instant::now();
            let reply = crate::mcp_native::parse_json(data.as_bytes()).unwrap();
            result = names("synthetic", &reply).unwrap();
            times.push(t.elapsed().as_nanos());
        }
        let payload = serde_json::json!({"times": times, "names": result});
        println!("PICKER_RESULT {payload}");
        io::stdout().flush().unwrap();
        let mut line = String::new();
        input.read_line(&mut line).unwrap();
        assert_eq!(line.trim(), "next");
    }
}
