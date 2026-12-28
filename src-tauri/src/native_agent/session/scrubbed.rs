//! Nothing this worker sends shows a key it has looked up, and nothing else in a message changes.
use super::*;
use std::cell::RefCell;

#[test]
fn an_event_and_a_reply_hide_a_key_and_keep_their_pixels_and_fields() {
    let events = RefCell::new(Vec::<String>::new());
    let config = Invocation {
        program: Default::default(),
        cwd: Default::default(),
        args: vec!["--native-agent".into(), "--local-visual".into()],
        env: vec![
            ("VAYUN_PROVIDER".into(), "ollama".into()),
            ("VAYUN_MODEL".into(), "offline-check".into()),
        ],
    };
    let engine = Engine::new(config, |line| events.borrow_mut().push(line));
    let task = Task::new("one", "act", Route::PlannerConsent("Look".into(), None), None);
    let pixels = format!("Bearer {}", 10_u64.pow(15));
    let question = r"Use made up phrase in C:\Users\ExampleName\notes.txt?";
    // The worker's own scrubber was made before the key was looked up.
    scrub::remember("made up phrase");
    engine.event(
        &task,
        "confirm",
        json!({"id":"native-visual-1","question":question,"preview":pixels}),
    );
    let sent: Value = serde_json::from_str(&events.take()[0]).unwrap();
    // The path stays: the person reads it on their own screen, as with the bridge.
    assert_eq!(
        sent,
        json!({"dir":"event","type":"confirm","task":"one","id":"native-visual-1","preview":pixels,
            "question":r"Use [redacted] in C:\Users\ExampleName\notes.txt?"})
    );
    engine.reply(
        Some("step-1"),
        "failed",
        "made up phrase",
        vec![
            json!({"type":"image","data":pixels}),
            json!({"type":"text","text":pixels}),
        ],
    );
    let sent: Value = serde_json::from_str(&events.take()[0]).unwrap();
    assert_eq!(
        sent,
        json!({"dir":"reply","type":"step_result","id":"step-1","outcome":"failed","note":"[redacted]","is_error":true,
            "content":[{"type":"image","data":pixels},{"type":"text","text":"Bearer [redacted]"}]})
    );
}
