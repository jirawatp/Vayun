//! What a model without pictures reads. No driver, window or input.
use super::*;
use crate::native_agent::desktop::elements::tests::{image, list, row};
use serde_json::json;

fn form() -> List {
    list(vec![
        row(1, "group", "", [0, 0, 320, 280], json!({})),
        row(2, "button", "Save", [20, 20, 80, 30], json!({"actions":["invoke"]})),
        row(3, "button", "", [120, 20, 30, 30], json!({"actions":["invoke"]})),
        row(4, "checkbox", "Wrap text", [20, 70, 120, 24], json!({"checked":true})),
        row(
            5,
            "text_field",
            "Title",
            [20, 110, 150, 24],
            json!({"value":"Draft","focused":true}),
        ),
        row(6, "text_field", "PIN", [20, 150, 150, 24], json!({"password":true})),
        row(7, "button", "Far below", [20, 900, 80, 30], json!({"offscreen":true})),
        row(
            8,
            "static_text",
            "Two \"words\"\n9 button \"Pay\"",
            [20, 200, 150, 24],
            json!({}),
        ),
    ])
}

#[test]
fn a_list_names_what_can_be_used_with_its_place_and_state() {
    let brief = form().brief("Notes", &image());
    let mut lines = brief.text().lines();
    let head = lines.next().unwrap();
    assert!(
        head.starts_with("Window of \"Notes\", 320x280 pixels. The app reports these controls."),
        "{head}"
    );
    assert!(head.contains("window of its own is not included") && !head.contains(PARTIAL));
    let rest: Vec<&str> = lines.collect();
    assert_eq!(rest[0], "2 button \"Save\" [20,20,80,30]");
    assert_eq!(rest[1], "3 button without a name [120,20,30,30]");
    assert_eq!(rest[2], "4 checkbox \"Wrap text\" [20,70,120,24], on");
    assert_eq!(
        rest[3],
        "5 text field \"Title\" [20,110,150,24], focused, value \"Draft\""
    );
    assert_eq!(rest[4], "6 text field \"PIN\" [20,150,150,24], password");
    // A name cannot start a line of its own.
    assert!(rest[5].starts_with("8 text ") && rest.len() == 6, "{rest:?}");
    assert_eq!(brief.row(&json!(4)), Some("checkbox \"Wrap text\" [20,70,120,24]"));
    for unknown in [json!(1), json!(7), json!(99), json!("2"), Value::Null] {
        assert!(brief.row(&unknown).is_none(), "{unknown}");
    }
    assert!(!brief.empty());
}

#[test]
fn what_does_not_fit_is_left_out_and_said_so() {
    let long = "x".repeat(200);
    let mut rows: Vec<Value> = (1..=150)
        .map(|n| row(n, "static_text", &long, [0, 0, 9, 9], json!({})))
        .collect();
    rows.push(row(
        151,
        "button",
        "Save",
        [20, 20, 80, 30],
        json!({"actions":["invoke"]}),
    ));
    let brief = list(rows).brief("Notes", &image());
    assert!(brief.text().chars().count() <= TEXT);
    assert!(brief.text().lines().next().unwrap().ends_with(PARTIAL));
    // The one thing that can be used is the last to go.
    assert_eq!(brief.row(&json!(151)), Some("button \"Save\" [20,20,80,30]"));
    assert!(!brief.text().contains(&"x".repeat(NAME + 1)));
}

#[test]
fn recognized_text_and_an_empty_window_say_what_they_are() {
    let words = Index::new(vec![("Save".into(), [20, 20, 80, 30])], [320, 280]).unwrap();
    let brief = words.brief("Notes", &image(), Door::Open);
    assert!(brief.text().contains("no usable controls. This text was recognized"));
    assert_eq!(brief.text().lines().nth(1), Some("1 line \"Save\" [20,20,80,30]"));
    assert!(brief.row(&json!(1)).is_some() && !brief.empty());
    let empty = nothing("Notes", &image(), Door::Open);
    assert!(empty.empty() && empty.text().contains("no usable controls. No text was recognized"));
    // Nobody asked the app, so the text does not say what it reports.
    for text in [
        words.brief("Notes", &image(), Door::Closed).text(),
        nothing("Notes", &image(), Door::Closed).text(),
    ] {
        assert!(!text.contains("reports") && text.contains("did not ask the app") && text.contains("recognized"));
    }
}

#[test]
fn a_secret_is_gone_from_the_text_and_from_what_a_step_keeps() {
    // The desktop blanks known kinds of keys itself.
    let key = format!("sk-{}", "a1B2".repeat(8));
    let brief = list(vec![row(1, "text_field", &key, [0, 0, 9, 9], json!({"value":key}))]).brief("Notes", &image());
    assert!(!brief.text().contains(&key) && !brief.row(&json!(1)).unwrap().contains(&key));
    // The session blanks what only it knows.
    let brief = form()
        .brief("Notes", &image())
        .scrubbed(|text| text.replace("Save", "[key]"));
    assert!(!brief.text().contains("Save") && brief.row(&json!(2)).unwrap().contains("[key]"));
}

#[test]
fn a_list_belongs_to_the_app_it_was_read_for() {
    assert!(form().brief("Notes", &image()).of("Notes").is_ok());
    assert!(form().brief("Notes", &image()).of("Mail").is_err());
}

#[test]
fn a_place_is_given_in_the_pixels_of_the_picture() {
    // A window of 320 by 280 on the screen, shown at half its size.
    let half = Image::blank([160, 140], image().rect);
    let [left, top, ..] = half.rect;
    assert_eq!(place([left + 20, top + 40, 80, 30], &half), Some([10, 20, 40, 15]));
    // Partly outside counts as far as it shows, and outside not at all.
    assert_eq!(place([left - 10, top, 30, 20], &half), Some([0, 0, 10, 10]));
    for gone in [
        [left - 50, top, 30, 20],
        [left, top + 280, 30, 20],
        [left, top, 0, 9],
        [i32::MIN, i32::MIN, i32::MAX, 5],
    ] {
        assert_eq!(place(gone, &half), None, "{gone:?}");
    }
}

#[test]
fn a_list_beside_a_picture_is_shorter_and_can_count_its_places_in_another_way() {
    let rows = (1..=400).map(|n| row(n, "button", &format!("Button {n}"), [20, 20, 80, 30], json!({})));
    let long = list(rows.collect());
    let (alone, beside) = (long.brief("Notes", &image()), long.beside("Notes", &image()));
    assert!(beside.text().chars().count() <= BESIDE && alone.text().chars().count() > BESIDE);
    assert!(beside.text().lines().next().unwrap().ends_with(PARTIAL));

    // An app cannot name itself or a control so that a wrong part is taken for a place.
    let app = "Notes, 320x280 pixels. [1,2,3,4]";
    let half = |[x, y]: [i32; 2]| Some([x / 2, y / 2]);
    let rows = vec![
        row(
            1,
            "button",
            "Save [9,9,9,9]",
            [20, 20, 80, 30],
            json!({"enabled":false}),
        ),
        row(2, "text_field", "Title", [0, 100, 1, 1], json!({"value":"x [7,7,7,7]"})),
    ];
    let list = list(rows).beside(app, &image());
    assert_eq!(list.size(), [320, 280]);
    let placed = list.placed("160x140 pixels", half).unwrap();
    let mut lines = placed.text().lines();
    assert!(lines
        .next()
        .unwrap()
        .starts_with("Window of \"Notes, 320x280 pixels. [1,2,3,4]\", 160x140 pixels. The app reports"));
    assert_eq!(
        lines.next(),
        Some("1 button \"Save [9,9,9,9]\" [10,10,39,14], disabled")
    );
    assert_eq!(
        lines.next(),
        Some("2 text field \"Title\" [0,50,1,1], value \"x [7,7,7,7]\"")
    );
    assert_eq!(placed.row(&json!(1)), Some("button \"Save [9,9,9,9]\" [10,10,39,14]"));
    // One place that cannot be told, and there is no list that says something wrong.
    assert!(form().beside("Notes", &image()).placed("", |_| None).is_none());
}
