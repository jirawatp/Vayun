//! What a receipt may say when the person worked on in another window.
use super::super::beside::{declined, without_the_person, BESIDE};
use super::*;
use crate::desktop_driver::gesture_reply_for_test;

fn accepted(kind: &str, target: &Value, reply: &Value) -> bool {
    let offer = match kind {
        "click" => gesture::Offer::Click {
            id: "primitive:1",
            family: "windows.windowMessage",
        },
        _ => gesture::Offer::Raw("primitive:1", kind == "drag"),
    };
    offer.confirmed(reply, target)
}

/// The person went from one window to another, with the mouse and a shortcut.
fn worked(reply: &Value) -> Value {
    let mut reply = reply.clone();
    let impact = &mut reply["impact"];
    for key in [
        "keyboardFocus",
        "cursor",
        "targetOrder",
        "clipboard",
        "inputActivity",
        "capture",
        "cursorClip",
    ] {
        impact["desktopChanges"][key] = json!("yes");
    }
    impact["foregroundChanged"] = json!("yes");
    impact["foregroundRestoration"] = json!("retained");
    for (count, look) in impact["observations"].as_array_mut().unwrap().iter_mut().enumerate() {
        look["activations"] = json!(count);
    }
    let last = impact["observations"].as_array_mut().unwrap().last_mut().unwrap();
    last["foreground"] = json!("unknown");
    last["focusKnown"] = json!(false);
    reply
}

#[test]
fn what_the_person_did_elsewhere_does_not_spoil_a_finished_gesture() {
    for kind in ["click", "scroll", "drag"] {
        let (target, reply) = gesture_reply_for_test(kind);
        assert!(accepted(kind, &target, &reply), "{kind}: {reply}");
        // Nothing to take out, so nothing changes.
        assert_eq!(without_the_person(reply.clone()), reply);
        let busy = worked(&reply);
        assert!(!accepted(kind, &target, &busy), "Act still says no");
        assert!(accepted(kind, &target, &without_the_person(busy)), "{kind}");
        // Only the pointer moved.
        let mut moved = reply.clone();
        for key in ["cursor", "inputActivity"] {
            moved["impact"]["desktopChanges"][key] = json!("yes");
        }
        assert!(accepted(kind, &target, &without_the_person(moved)));
    }
}

#[test]
fn nothing_else_is_put_down_to_the_person() {
    let (target, reply) = gesture_reply_for_test("click");
    // Without input of theirs the change is not theirs.
    for activity in ["no", "unknown"] {
        let mut other = worked(&reply);
        other["impact"]["desktopChanges"]["inputActivity"] = json!(activity);
        assert!(!accepted("click", &target, &without_the_person(other)), "{activity}");
    }
    for (path, value) in [
        ("/impact/desktopChanges/globalInput", json!("yes")),
        ("/impact/desktopChanges/another", json!("yes")),
        ("/impact/observations/0/foreground", json!("target")),
        ("/impact/observations/1/foreground", json!("target")),
        ("/impact/observations/1/activations", Value::Null),
        ("/impact/observations/1/activityKnown", json!(false)),
        ("/impact/coverage", json!("partial")),
        ("/impact/clipboardRestoration", json!("restored")),
        ("/impact/effects/0/transport", json!("global")),
        ("/dispatch", json!("mayHaveDispatched")),
        ("/cleanup", json!("incomplete")),
    ] {
        let mut other = worked(&reply);
        match other.pointer_mut(path) {
            Some(place) => *place = value,
            None => other["impact"]["desktopChanges"]["another"] = value,
        }
        assert!(!accepted("click", &target, &without_the_person(other)), "{path}");
    }
}

#[test]
fn only_a_refusal_before_the_first_message_is_an_ordinary_answer() {
    let error = |code: &str, effect: &str| json!({"code":code,"effect":effect});
    for code in ["stale_target", "snapshot_expired", "input_unavailable"] {
        assert_eq!(declined(&error(code, "none")), Some(BESIDE));
        for effect in ["unknown", "partial", ""] {
            assert_eq!(declined(&error(code, effect)), None, "{code} {effect}");
        }
    }
    for code in ["execution_unknown", "deadline_exceeded", "cancelled", ""] {
        assert_eq!(declined(&error(code, "none")), None, "{code}");
    }
    assert_eq!(declined(&Value::Null), None);
}
