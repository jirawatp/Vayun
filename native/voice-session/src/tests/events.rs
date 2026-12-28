//! Every event has the fields of `protocol/fixtures.jsonl`, and nothing that a log could print holds what was said.

use std::collections::BTreeSet;

use vayun_realtime::rules::TaskView;

use super::*;

const FIXTURES: &str = include_str!("../../../../protocol/fixtures.jsonl");

fn fixtures(kind: &str) -> Vec<Value> {
    FIXTURES
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).expect("a line of JSON"))
        .filter(|line| line["dir"] == "event" && line["type"] == kind)
        .collect()
}

fn known<const N: usize>(value: &Value, of: [&'static str; N]) -> &'static str {
    of.into_iter()
        .find(|name| value == name)
        .unwrap_or_else(|| panic!("{value}"))
}

/// The event that a line of the fixtures is, or None for the reviewed Mac preview, which this crate does not have.
fn read(line: &Value) -> Option<Event> {
    let text = |name: &str| line[name].as_str().unwrap().to_owned();
    let flag = |name: &str| line[name].as_bool().unwrap();
    Some(match line["type"].as_str().unwrap() {
        "live_voice" if line["voice_provider"] == "gpt-live" => return None,
        "live_voice" => Event::State {
            provider: match &line["voice_provider"] {
                Value::Null => "gemini",
                named => known(named, ["gemini", "openai", "openrouter", "qwen"]),
            },
            on: flag("on"),
            connected: flag("connected"),
            spent_usd: line["spent_usd"].as_f64().unwrap(),
            reason: text("reason"),
        },
        "voice_intent" => Event::Intent {
            intent: known(&line["intent"], ["start_task", "steer", "answer", "cancel_next"]),
            text: text("text"),
            heard: text("heard"),
            done: flag("done"),
            note: text("note"),
        },
        "voice_request" => Event::Request {
            text: text("text"),
            heard: text("heard"),
            submit: flag("submit"),
            early: line["early"].as_bool().unwrap_or(false),
        },
        "voice_steer" => Event::Steer {
            task: text("task"),
            text: text("text"),
        },
        "voice_answer" => Event::Answer {
            task: text("task"),
            id: text("id"),
            allow: flag("allow"),
        },
        "voice_queue" => Event::Queue {
            text: text("text"),
            count: line["count"].as_u64().unwrap() as usize,
        },
        "voice_alert" => Event::Alert(text("text")),
        "voice_activity" => Event::Activity {
            state: known(&line["state"], ["listening", "hearing", "thinking", "speaking"]),
            text: text("text"),
            resumes: flag("resumes"),
        },
        "voice_audio" => Event::Audio(vec![0, 0]),
        "voice_cut" => Event::Cut,
        "voice_ready" => Event::Ready,
        "voice_listening" => Event::Listening,
        other => panic!("{other}"),
    })
}

const KINDS: [&str; 12] = [
    "live_voice",
    "voice_intent",
    "voice_request",
    "voice_steer",
    "voice_answer",
    "voice_queue",
    "voice_alert",
    "voice_activity",
    "voice_audio",
    "voice_cut",
    "voice_ready",
    "voice_listening",
];

#[test]
fn each_event_is_its_line_of_the_protocol() {
    for kind in KINDS {
        let lines = fixtures(kind);
        assert!(!lines.is_empty(), "{kind}");
        for mut line in lines {
            let Some(event) = read(&line) else {
                continue;
            };
            if kind == "live_voice" && line["voice_provider"].is_null() {
                line["voice_provider"] = "gemini".into(); // the one line from before there were others
            }
            assert_eq!(event.to_json(), line);
            assert_eq!(event.kind(), kind);
        }
    }
}

#[test]
fn what_a_whole_conversation_emits_has_the_fields_of_the_protocol() {
    let keys = |line: &Value| line.as_object().unwrap().keys().cloned().collect::<BTreeSet<_>>();
    let mut v = Voice::answering();
    v.speak("改成发给李四");
    v.says([ear("change", "改成发给李四"), reply(0.1), done()]);
    v.ask("c1");
    v.with(|s, w, _| s.asks(w, "Allow paste?", None));
    v.says([done()]);
    v.speak("可以");
    v.says([ear_with("answer", "可以", json!({"answer": "allow"})), done()]);
    v.speak("然后打开备忘录新建一个笔记");
    v.says([ear("request", "然后打开备忘录新建一个笔记"), done()]);
    v.speak("那个红色的");
    v.says([done()]);
    v.finish("Done.");
    let seen: BTreeSet<&str> = v.kinds().into_iter().collect();
    assert!(
        KINDS
            .iter()
            .filter(|k| **k != "voice_listening")
            .all(|k| seen.contains(k)),
        "{seen:?}"
    );
    for event in &v.events {
        let mut line = event.to_json();
        let mut one = fixtures(event.kind()).pop().unwrap();
        for optional in ["early", "voice_provider"] {
            line.as_object_mut().unwrap().remove(optional);
            one.as_object_mut().unwrap().remove(optional);
        }
        assert_eq!(keys(&line), keys(&one), "{event:?}");
    }
}

#[test]
fn spent_money_is_told_to_four_places() {
    let state = Event::State {
        provider: "qwen",
        on: true,
        connected: true,
        spent_usd: 0.003_149_9,
        reason: String::new(),
    };
    assert_eq!(state.to_json()["spent_usd"], 0.0031);
}

#[test]
fn nothing_said_shown_or_asked_is_in_what_a_log_could_print() {
    let word = "bluebird";
    let text = || word.to_owned();
    let task = TaskView {
        running: true,
        paused: false,
        asked: false,
        question: Some(text()),
        card: true,
        progress: Some(text()),
    };
    let events = [
        Event::State {
            provider: "qwen",
            on: true,
            connected: true,
            spent_usd: 0.0,
            reason: text(),
        },
        Event::Intent {
            intent: "steer",
            text: text(),
            heard: text(),
            done: true,
            note: text(),
        },
        Event::Request {
            text: text(),
            heard: text(),
            submit: true,
            early: true,
        },
        Event::Steer {
            task: "t1".into(),
            text: text(),
        },
        Event::Answer {
            task: "t1".into(),
            id: text(),
            allow: true,
        },
        Event::Queue { text: text(), count: 1 },
        Event::Alert(text()),
        Event::Activity {
            state: "hearing",
            text: text(),
            resumes: true,
        },
        Event::Audio(word.into()),
    ];
    let mut printed = format!("{events:?}");
    let sends = [
        Send::Audio(word.into()),
        Send::Frame {
            task: true,
            jpeg: word.into(),
        },
        Send::Task(task.clone()),
        Send::Context(text()),
        Send::ToolResult {
            call_id: text(),
            result: text(),
        },
        Send::Respond {
            call_id: text(),
            result: text(),
        },
        Send::Say(text()),
    ];
    printed += &format!("{sends:?}");
    let id = ConnId(1);
    let opening = Opening {
        id,
        answers: true,
        language: Some(text()),
        task: Some(task),
    };
    printed += &format!("{opening:?} {:?}", Output::Connect(opening.clone()));
    printed += &format!(
        "{:?}",
        Question {
            id: "c1".into(),
            words: text()
        }
    );
    printed += &format!(
        "{:?}",
        Block {
            pcm: word.as_bytes(),
            edges: &[Edge::Start(word.as_bytes())],
            speaking: true,
            speech_s: 0.1
        }
    );
    // A frame's bytes as numbers would be its content too.
    assert!(!printed.contains(word) && !printed.contains("98, 108"), "{printed}");
}

#[test]
fn a_log_line_can_hold_only_codes_and_sizes() {
    let mut v = Voice::running();
    v.speak("my secret project name is bluebird");
    v.says([ear("change", "my secret project name is bluebird"), done()]);
    assert!(!v.marks.is_empty());
    assert!(!format!("{:?}", v.marks).contains("bluebird"));
}
