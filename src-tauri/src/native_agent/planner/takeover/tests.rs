use super::*;

#[test]
fn the_reason_is_one_short_line_without_hidden_marks() {
    for (words, kept) in [
        ("Ctrl+S saves the note", Some("Ctrl+S saves the note")),
        ("one\r\ntwo\tthree  four", Some("one two three four")),
        ("a\u{202e}b\u{200b}c\u{e0041}\u{feff}", Some("abc")),
        ("ends” “here", Some("ends\" \"here")),
        ("บันทึกโน้ต", Some("บันทึกโน้ต")),
        (" \u{2066}\n ", None),
        ("", None),
    ] {
        assert_eq!(reason(words).as_deref(), kept, "{words:?}");
    }
    let long = reason(&"é".repeat(REASON + 1)).unwrap();
    assert_eq!(long.chars().count(), REASON + 1);
    assert!(long.ends_with('…'));
}

#[test]
fn only_an_activate_carries_a_reason() {
    let step = json!({"version":1,"kind":"activate","app":"Notes","why":"x"});
    assert!(explained(&step));
    // Nobody else takes one with it: a dry run, a guide or another agent.
    assert!(!valid_action(&step) && !listed::valid(&step));
    for bad in [
        json!({"version":1,"kind":"open","app":"Notes","why":"x"}),
        json!({"version":2,"kind":"activate","app":"Notes","why":"x"}),
        json!({"version":1,"kind":"read","app":"Notes","why":"x"}),
        json!({"version":1,"kind":"activate","app":"Notes","why":1}),
        json!({"version":1,"kind":"activate","app":"Notes"}),
        json!({"version":1,"kind":"activate","app":"Notes","why":"x","more":1}),
        json!({"version":1,"kind":"activate","app":"Notes","why":"x".repeat(2049)}),
    ] {
        assert!(!explained(&bad), "{bad}");
    }
}

#[test]
fn the_rules_name_the_step_only_where_it_may_be_asked_for() {
    let mut takeover = Takeover::default();
    assert_eq!(takeover.rules(), "");
    takeover.allowed = true;
    assert_eq!(takeover.rules(), OFFER);
    assert!(OFFER.contains("one exception") && OFFER.contains("They are asked first"));
    takeover.ahead = Some(("Notes".into(), false, visual::Editor::Off));
    assert_eq!(takeover.rules(), AHEAD);
}
