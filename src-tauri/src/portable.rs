//! The portable demo admits only the local overlay's fixed, in-memory script.
//! No request can supply an executable, provider, driver, target or input.
use crate::{
    agent::{Agent, Sink},
    backend::Invocation,
};
use serde_json::{json, Value};
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};

pub(crate) const MARKER: &str = "VAYUN_PORTABLE_RUST_DEMO_V1";
const FAILED: &str = "The portable Rust demo did not match the expected simulation.";

pub(crate) fn invocation() -> Invocation {
    Invocation {
        program: Default::default(),
        args: vec![
            "--native-agent".into(),
            "--fake".into(),
            "--ui-demo".into(),
            "--confirm-all".into(),
        ],
        cwd: Default::default(),
        env: Vec::new(),
    }
}

/// An agent that can run nothing but the script.
pub(crate) fn agent(sink: Sink) -> Agent {
    Agent::new(sink).with_overlay_route(|_, _| Ok(invocation()))
}

fn prompt_id(value: &Value) -> bool {
    value
        .as_str()
        .and_then(|s| s.strip_prefix("native-"))
        .is_some_and(|hex| hex.len() == 32 && hex.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)))
}

fn words(text: &str) -> bool {
    text.len() <= 8192 && !text.chars().any(|c| c.is_control() && !matches!(c, '\t' | '\n' | '\r'))
}

/// Validate the original wire line before stripping any remote or settings
/// fields. The engine still checks ownership, expiry and single-use answers.
pub(crate) fn allowed(line: &str) -> bool {
    if line.len() > 256 * 1024 {
        return false;
    }
    let Some(Value::Object(obj)) = crate::mcp_native::parse_json(line.as_bytes()) else {
        return false;
    };
    let string = |key: &str| obj.get(key).and_then(Value::as_str);
    let only = |keys: &[&str]| {
        obj.keys()
            .all(|key| matches!(key.as_str(), "dir" | "type") || keys.contains(&key.as_str()))
    };
    let mode =
        || matches!(string("mode"), Some("act" | "dry" | "guide")) && obj.get("background").is_none_or(|v| v == false);
    if string("dir") != Some("command") {
        return false;
    }
    let kind = string("type");
    if kind == Some("set_mode") {
        return only(&["mode", "background"]) && mode();
    }
    let named = |s: &str| !s.is_empty() && s.len() <= 256 && s.trim() == s && !s.chars().any(char::is_control);
    if !string("task").is_some_and(named) {
        return false;
    }
    let request = || {
        string("text").is_some_and(|s| !s.trim().is_empty() && words(s))
            && obj.get("ui").is_none_or(|value| {
                value
                    .as_array()
                    .is_some_and(|ui| ui.is_empty() || (ui.len() == 1 && ui[0] == "confirm_picture"))
            })
    };
    match kind {
        Some("start") => only(&["task", "text", "mode", "ui", "background"]) && mode() && request(),
        Some("follow_up") => {
            only(&[
                "task",
                "text",
                "ui",
                "previous_task",
                "previous_request",
                "previous_summary",
            ]) && request()
                && obj
                    .get("previous_task")
                    .is_none_or(|value| value.as_str().is_some_and(named))
                && match (obj.get("previous_request"), obj.get("previous_summary")) {
                    (None, None) => true,
                    (Some(Value::String(a)), Some(Value::String(b))) => words(a) && words(b),
                    _ => false,
                }
        }
        Some("pause" | "resume" | "stop") => only(&["task"]),
        Some("answer") => {
            only(&["task", "id", "allow"])
                && obj.get("id").is_some_and(prompt_id)
                && obj.get("allow").is_some_and(Value::is_boolean)
        }
        _ => false,
    }
}

struct Check {
    agent: Agent,
    events: mpsc::Receiver<String>,
    deadline: Instant,
    prompts: Vec<String>,
}

impl Check {
    fn send(&self, command: Value) -> Result<(), &'static str> {
        let line = command.to_string();
        if !allowed(&line) {
            return Err(FAILED);
        }
        self.agent.send(&line);
        Ok(())
    }

    fn event(&self, task: &str, kind: &str) -> Result<Value, &'static str> {
        let left = self.deadline.checked_duration_since(Instant::now()).ok_or(FAILED)?;
        let line = self.events.recv_timeout(left).map_err(|_| FAILED)?;
        let event = crate::mcp_native::parse_json(line.as_bytes()).ok_or(FAILED)?;
        if event["dir"] != "event" || event["task"] != task || event["type"] != kind {
            return Err(FAILED);
        }
        Ok(event)
    }

    fn step(&self, task: &str, n: usize, title: &str) -> Result<(), &'static str> {
        let event = self.event(task, "step")?;
        if event["n"] != n || event["title"] != title || event["dry"] != false {
            return Err(FAILED);
        }
        Ok(())
    }

    fn begin(&self, task: &str) -> Result<(), &'static str> {
        self.send(json!({"dir":"command","type":"start","mode":"act","task":task,
            "text":"Export this report as a PDF","ui":["confirm_picture"]}))?;
        self.event(task, "thinking")?;
        self.step(task, 1, "Reading the window")
    }

    // This private channel belongs to a newly created synthetic Agent only.
    // Never inspect or answer a prompt from an existing app or live task.
    fn run(&mut self, task: &str, accept: bool) -> Result<usize, &'static str> {
        self.begin(task)?;
        self.event(task, "thinking")?;
        let mut steps = 1;
        let mut declined: Option<String> = None;
        for title in ["Opening the File menu", "Clicking Export"] {
            let prompt = self.event(task, "confirm")?;
            let id = prompt["id"].as_str().ok_or(FAILED)?;
            if !prompt_id(&prompt["id"])
                || self.prompts.iter().any(|prior| prior == id)
                || prompt["question"] != format!("{title}?")
                || prompt.get("step_id").is_some()
            {
                return Err(FAILED);
            }
            self.prompts.push(id.to_owned());
            let answer =
                |id: &str, allow: bool| json!({"dir":"command","type":"answer","task":task,"id":id,"allow":allow});
            if let Some(stale) = declined.as_deref() {
                // A late approval for the declined first question must not
                // approve the second one. Its step would fail the check below.
                self.send(answer(stale, true))?;
            }
            self.send(answer(id, accept))?;
            if accept {
                steps += 1;
                self.step(task, steps, title)?;
                self.event(task, "thinking")?;
            } else {
                declined = Some(id.to_owned());
            }
        }
        steps += 1;
        self.step(task, steps, "Checking the saved file")?;
        self.event(task, "thinking")?;
        let done = self.event(task, "done")?;
        let summary = if accept {
            "Finished all 4 steps"
        } else {
            "Finished 2 of 4 steps"
        };
        if done["steps"] != steps || done["summary"] != summary || self.agent.is_busy() {
            return Err(FAILED);
        }
        Ok(steps)
    }
}

pub(crate) fn self_check() -> Result<Value, &'static str> {
    let config = invocation();
    if !crate::native_agent::selected(&config)
        || config.args != ["--native-agent", "--fake", "--ui-demo", "--confirm-all"]
        || !config.env.is_empty()
        || !config.cwd.as_os_str().is_empty()
        || allowed(r#"{"dir":"command","type":"input_settings","confirm_all":false}"#)
    {
        return Err(FAILED);
    }
    let (tx, events) = mpsc::sync_channel(8);
    // The fixed script is the only worker. No app handles, settings, model
    // credentials, live agent or capture source are attached.
    let agent = agent(Arc::new(move |line| {
        let _ = tx.send(line);
    }));
    let mut check = Check {
        agent,
        events,
        deadline: Instant::now() + Duration::from_secs(25),
        prompts: Vec::with_capacity(4),
    };
    let confirmed = check.run("accepted", true)?;
    let after_declines = check.run("declined", false)?;
    let skipped = confirmed.checked_sub(after_declines).ok_or(FAILED)?;
    check.begin("stop")?;
    check.send(json!({"dir":"command","type":"stop","task":"stop"}))?;
    check.event("stop", "stopped")?;
    if confirmed != 4 || skipped != 2 || check.prompts.len() != 4 || check.agent.is_busy() {
        return Err(FAILED);
    }
    Ok(
        json!({"demo":MARKER,"confirmed":confirmed,"skipped":skipped,"prompts":check.prompts.len(),
        "stopped":true,"python":false}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_only_the_overlay_simulation_vocabulary() {
        for mode in ["act", "dry", "guide"] {
            assert!(allowed(
                &json!({"dir":"command","type":"set_mode","mode":mode}).to_string()
            ));
            assert!(allowed(
                &json!({"dir":"command","type":"start","mode":mode,"background":false,
                "task":"t","text":"ทดสอบ","ui":["confirm_picture"]})
                .to_string()
            ));
        }
        for kind in ["pause", "resume", "stop"] {
            assert!(allowed(&json!({"dir":"command","type":kind,"task":"t"}).to_string()));
        }
        assert!(allowed(
            r#"{"dir":"command","type":"follow_up","task":"t","text":"Again","ui":[]}"#
        ));
        assert!(allowed(
            &json!({"dir":"command","type":"follow_up","task":"t","text":"Again",
            "previous_request":"First","previous_summary":"Finished all 4 steps","ui":["confirm_picture"]})
            .to_string()
        ));
        for (before, ok) in [(json!("t"), true), (json!(""), false), (json!(1), false)] {
            let line = json!({"dir":"command","type":"follow_up","task":"u","text":"Again","previous_task":before,
                "previous_request":"First","previous_summary":"Stopped","ui":["confirm_picture"]});
            assert_eq!(allowed(&line.to_string()), ok);
        }
        for allow in [false, true] {
            assert!(allowed(
                &json!({"dir":"command","type":"answer","task":"t",
                "id":format!("native-{:032x}", 1),"allow":allow})
                .to_string()
            ));
        }
    }

    #[test]
    fn protocol_or_setting_overrides_cannot_select_a_different_worker_or_remove_approval() {
        let start = json!({"dir":"command","type":"start","task":"t","text":"Demo","mode":"act"});
        assert!(allowed(&start.to_string()));
        for (field, value) in [
            ("dir", json!("event")),
            ("task", json!("")),
            ("text", json!(" ")),
            ("mode", json!("background")),
            ("ui", json!(["voice"])),
            ("remote", json!("other")),
            ("early", json!(true)),
            ("background", json!(true)),
            ("confirm_all", json!(false)),
            ("code", json!("computer.read()")),
            ("notes", json!({})),
            ("provider", json!("local")),
        ] {
            let mut command = start.clone();
            command[field] = value;
            assert!(!allowed(&command.to_string()));
        }
        for invalid in [
            r#"{"dir":"command","type":"input_settings","confirm_all":false,"pause_on_input":false}"#,
            r#"{"dir":"command","type":"set_live_voice","on":false}"#,
            r#"{"dir":"command","type":"set_live_voice","on":true}"#,
            r#"{"dir":"command","type":"voice_pcm","task":"t"}"#,
            r#"{"dir":"command","type":"private_mode","on":false}"#,
            r#"{"dir":"command","type":"set_mode","mode":"act","background":true}"#,
            r#"{"dir":"command","type":"drive","mode":"act","task":"t","text":"Demo"}"#,
            r#"{"dir":"command","type":"step","task":"t","id":"one","code":"computer.read()"}"#,
            r#"{"dir":"command","type":"follow_up","task":"t","text":"Again","steer":true}"#,
            r#"{"dir":"command","type":"answer","task":"t","id":"wrong","allow":true}"#,
            r#"{"dir":"command","type":"pause","task":"t","allow":true}"#,
            r#"{"dir":"command","type":"drive","ty\u0070e":"stop","task":"t"}"#,
            r#"{"dir":"command","type":"resume","task":"t"}{}"#,
        ] {
            assert!(!allowed(invalid));
        }
        assert!(!allowed(&" ".repeat(256 * 1024 + 1)));
    }

    #[test]
    fn isolated_worker_checks_both_decisions_and_stops_without_a_driver() {
        assert_eq!(
            self_check().unwrap(),
            json!({"demo":"VAYUN_PORTABLE_RUST_DEMO_V1","confirmed":4,"skipped":2,
                "prompts":4,"stopped":true,"python":false})
        );
    }
}
