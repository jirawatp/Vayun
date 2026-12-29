//! Lists and actions through a real session and the real thread, on a window
//! made of values.
use super::{
    fake::Fake,
    reader::Reader,
    tree::{Checked, Expansion, Fault},
    worker::{Gate, Worker},
    State,
};
use crate::desktop_driver::{
    directory::{
        system::{fake::Fake as Directory, Hwnd},
        Windows,
    },
    request::{fake::Manual, Cancel, LastInput},
    screen::fake::Fake as Screen,
    serve::Runtime,
    session::{Context, Session},
    wire::{Code, Effect, Failure, Method, Result},
};
use serde_json::{json, Value};
use std::{
    rc::Rc,
    sync::{mpsc, Arc},
    time::{Duration, Instant},
};

const APP: Hwnd = Hwnd(40);
const SECOND: Duration = Duration::from_secs(1);

struct Bench {
    session: Session,
    fake: Fake,
    directory: Directory,
    screen: Screen,
    clock: Manual,
    last_input: LastInput,
    target: Value,
}

fn all() -> Value {
    json!({"maxElements": 100, "maxDepth": 20, "maxText": 100, "offscreen": false})
}

impl Bench {
    fn new() -> Self {
        let directory = Directory::new();
        directory.process(7, "notes");
        directory.window(APP.0, 7, "Draft");
        let mut windows = Windows::new("s".into(), Arc::new(directory.clone()), directory.registry.clone());
        let clock = Manual::new();
        let request = clock.request(SECOND).0;
        let row = windows.catalogue("notes", &request).unwrap()["windows"][0]["window"].clone();
        let target = json!({"session": "s", "instance": row["instance"], "rootWindow": row["window"],
            "surface": row["surface"], "node": null, "capture": null});
        let fake = Fake::new(APP, 7);
        let screen = Screen::new();
        let mut cx = Context::new(windows, Rc::new(screen.clone()));
        let inside = fake.clone();
        cx.elements = State(Worker::new(Arc::new(move || {
            Ok(Box::new(Reader::new(inside.clone(), Arc::new(inside.clone()))))
        })));
        Self {
            last_input: cx.last_input.clone(),
            session: Session::new("s".into(), false, cx),
            fake,
            directory,
            screen,
            clock,
            target,
        }
    }

    fn call(&mut self, method: Method, params: &Value, time: Duration) -> Result<Value> {
        let request = self.clock.request(time).0;
        self.session.perform(method, params, &request)
    }

    fn finish(&mut self, operation: &str) -> bool {
        let end = self.call(Method::Finish, &json!({"operation": operation}), SECOND);
        end.unwrap()["cleanup"] == "complete"
    }

    fn list(&mut self, read: Value) -> Result<Value> {
        let begin = json!({"mode": "read", "target": self.target, "intent": {"kind": "read", "parameters": {}}});
        let operation = self.call(Method::Begin, &begin, 6 * SECOND)?["operation"].clone();
        let params = json!({"operation": operation, "target": self.target, "read": read});
        let reply = self.call(Method::Elements, &params, 6 * SECOND);
        assert!(self.finish(operation.as_str().unwrap()));
        reply
    }

    fn begin(&mut self, parameters: &Value) -> Result<String> {
        let params = json!({"mode": "write", "target": self.target,
            "intent": {"kind": "element", "parameters": parameters}});
        let reply = self.call(Method::Begin, &params, 6 * SECOND)?;
        Ok(reply["operation"].as_str().unwrap().to_owned())
    }

    fn execute(&mut self, operation: &str) -> Result<Value> {
        let params = json!({"operation": operation, "step": 1, "command": {"kind": "element_action",
            "primitiveId": "element", "target": self.target, "foreground": false}});
        self.call(Method::Execute, &params, Duration::from_millis(2500))
    }

    /// Lists, begins, lets the window change, executes and finishes.
    fn act_after(
        &mut self,
        place: usize,
        action: &str,
        value: Option<&str>,
        change: impl FnOnce(&Fake),
    ) -> Result<Value> {
        let list = self.list(all())?;
        let mut parameters = json!({"snapshot": list["snapshot"], "element": place, "action": action});
        if let Some(value) = value {
            parameters["value"] = json!(value);
        }
        let operation = self.begin(&parameters)?;
        change(&self.fake);
        let result = self.execute(&operation);
        assert!(self.finish(&operation));
        result
    }

    fn act(&mut self, place: usize, action: &str) -> Result<Value> {
        self.act_after(place, action, None, |_| {})
    }

    /// Nothing but reads happened.
    fn untouched(&self) -> bool {
        self.fake.log().iter().all(|entry| entry.starts_with("text "))
    }
}

fn names(list: &Value) -> Vec<(u64, u64, &str)> {
    let rows = list["elements"].as_array().unwrap().iter();
    rows.map(|row| {
        let number = |key: &str| row[key].as_u64().unwrap();
        (number("number"), number("depth"), row["name"].as_str().unwrap())
    })
    .collect()
}

#[test]
fn a_list_has_every_control_once_in_the_order_of_reading() {
    let mut bench = Bench::new();
    let fake = &bench.fake;
    let bar = fake.add(Some(0), "group", "", |_| {});
    let save = fake.add(Some(bar), "button", "Save", |item| {
        item.facts.offers.invoke = true;
        item.facts.focusable = Some(true);
    });
    // Says the same as its button.
    fake.add(Some(save), "static_text", "Save", |_| {});
    fake.add(Some(bar), "checkbox", "Wrap", |item| {
        item.facts.offers.toggle = true;
        item.facts.checked = Some(Checked::Mixed);
        item.facts.enabled = Some(false);
    });
    fake.add(Some(0), "tree_item", "Folder", |item| {
        item.facts.offers.expand = true;
        item.facts.offers.select = true;
        item.facts.expansion = Some(Expansion::Collapsed);
        item.facts.selected = Some(true);
        item.facts.focused = Some(true);
    });
    fake.add(Some(0), "button", "Below", |item| item.facts.offscreen = Some(true));
    let list = bench.list(all()).unwrap();
    assert_eq!(
        names(&list),
        [(0, 0, "Draft"), (1, 1, "Save"), (2, 1, "Wrap"), (3, 1, "Folder")]
    );
    assert_eq!(list["target"], bench.target);
    assert_eq!(list["window"], json!({"rect": [0, 0, 800, 600], "inFront": false}));
    assert_eq!((&list["focused"], &list["offscreen"]), (&json!(3), &json!(1)));
    assert_eq!(list["stopReasons"], json!([]));
    assert!(list["snapshot"].as_str().unwrap().starts_with("elements:"));
    assert_eq!(
        list["elements"][1],
        json!({"number": 1, "depth": 1, "parent": 0, "role": "button", "name": "Save", "value": null,
            "truncated": false, "enabled": true, "focused": null, "password": false, "offscreen": false,
            "rect": [10, 20, 30, 40], "checked": null, "selected": null, "expanded": null,
            "actions": ["invoke", "focus"]})
    );
    let wrap = &list["elements"][2];
    assert_eq!((&wrap["checked"], &wrap["actions"]), (&json!("mixed"), &json!([])));
    let folder = &list["elements"][3];
    assert_eq!(folder["actions"], json!(["select", "expand"]));
    assert_eq!(
        (&folder["selected"], &folder["expanded"]),
        (&json!(true), &json!(false))
    );
    // With what is out of view: it comes after everything else in number.
    let mut everything = all();
    everything["offscreen"] = json!(true);
    let first = bench
        .fake
        .add(Some(0), "button", "Far", |item| item.facts.offscreen = Some(true));
    bench.fake.button("Near");
    let list = bench.list(everything).unwrap();
    assert_eq!(
        names(&list)[4..],
        [(5, 1, "Below"), (6, 1, "Far"), (4, 1, "Near")],
        "{first}"
    );
    assert!(bench.untouched());
}

#[test]
fn an_element_keeps_its_number_and_no_number_is_used_twice() {
    let mut bench = Bench::new();
    let (one, two) = (bench.fake.button("One"), bench.fake.button("Two"));
    assert_eq!(names(&bench.list(all()).unwrap())[1..], [(1, 1, "One"), (2, 1, "Two")]);
    bench.fake.change(one, |item| item.gone = true);
    let unnamed = bench.fake.button("No identity");
    bench.fake.change(unnamed, |item| item.facts.id.clear());
    bench.fake.change(two, |item| item.facts.name = "Second".into());
    let list = bench.list(all()).unwrap();
    assert_eq!(names(&list)[1..], [(2, 1, "Second"), (3, 1, "No identity")]);
    assert_eq!(list["elements"][2]["actions"], json!([]));
    let list = bench.list(all()).unwrap();
    assert_eq!(names(&list)[1..], [(2, 1, "Second"), (4, 1, "No identity")]);
    // Even though it can be named, it cannot be proved.
    let parameters = json!({"snapshot": list["snapshot"], "element": 4, "action": "invoke"});
    assert_eq!(bench.begin(&parameters).unwrap_err().code, Code::UnsupportedOperation);
}

#[test]
fn a_password_is_never_read_or_set() {
    let mut bench = Bench::new();
    let secret = bench.fake.field("Password", "open sesame");
    let unknown = bench.fake.field("Pin", "zulu");
    let shown = bench.fake.field("User", "ann");
    bench.fake.change(secret, |item| item.facts.password = Some(true));
    bench.fake.change(unknown, |item| item.facts.password = None);
    // What is typed can also stand below the field.
    for field in [secret, unknown] {
        bench.fake.add(Some(field), "static_text", "leaked", |_| {});
    }
    let list = bench.list(all()).unwrap();
    assert_eq!(names(&list).len(), 4);
    let row = |place: usize| &list["elements"][place];
    for (place, password) in [(secret, json!(true)), (unknown, Value::Null)] {
        assert_eq!(
            (&row(place)["password"], &row(place)["value"]),
            (&password, &Value::Null)
        );
        assert_eq!(row(place)["actions"], json!([]));
    }
    assert_eq!(
        (&row(3)["value"], &row(3)["actions"]),
        (&json!("ann"), &json!(["set_value"]))
    );
    assert_eq!(bench.fake.log(), [format!("text {shown}")]);
    // Words that cannot come up by chance in a random token.
    for text in ["sesame", "zulu", "leaked"] {
        assert!(!list.to_string().contains(text));
    }
    for element in [1, 2] {
        let refused = bench.act_after(element, "set_value", Some("x"), |_| {}).unwrap_err();
        assert_eq!(refused.code, Code::InputUnavailable);
    }
    // It turns into a password between the list and the action.
    let turned = |fake: &Fake| fake.change(shown, |item| item.facts.password = Some(true));
    assert!(bench.act_after(3, "set_value", Some("x"), turned).is_err());
    assert!(bench.untouched());
}

/// The text of a document repeats what is below it. What was left out of the
/// list, for whatever reason, must not come back through that text.
#[test]
fn a_document_gives_its_text_only_if_nothing_below_it_was_left_out() {
    let read = |elements: u32, depth: u32| json!({"maxElements": elements, "maxDepth": depth, "maxText": 100, "offscreen": false});
    type Below = fn(&Fake, usize);
    let secret = |fake: &Fake, parent: usize| {
        fake.add(Some(parent), "text_field", "Pin", |item| {
            item.facts.password = Some(true);
            item.facts.offscreen = Some(true);
        });
    };
    let cases: [(&str, Value, bool, Below); 10] = [
        ("nothing below", read(100, 20), true, |_, _| {}),
        ("a frame without a name", read(100, 20), true, |fake, page| {
            fake.add(Some(page), "group", "", |_| {});
        }),
        ("a field out of view", read(100, 20), false, secret),
        ("a field out of view in a frame", read(100, 20), false, |fake, page| {
            let frame = fake.add(Some(page), "group", "", |_| {});
            fake.add(Some(frame), "text_field", "Pin", |item| {
                item.facts.offscreen = Some(true)
            });
        }),
        (
            "a field that repeats an identity",
            read(100, 20),
            false,
            |fake, page| {
                fake.add(Some(page), "text_field", "Pin", |item| {
                    item.facts.id = vec![42, page as i32]
                });
            },
        ),
        ("a protected frame", read(100, 20), false, |fake, page| {
            fake.add(Some(page), "group", "", |item| item.facts.password = Some(true));
        }),
        ("a field below the last level", read(100, 1), false, |fake, page| {
            fake.add(Some(page), "text_field", "Pin", |item| item.facts.password = Some(true));
        }),
        ("a field after the last element", read(2, 20), false, |fake, page| {
            fake.add(Some(page), "text_field", "Pin", |item| item.facts.password = Some(true));
        }),
        (
            "a page that does not say what is in it",
            read(100, 20),
            false,
            |fake, page| {
                fake.hook(move |_, name, place| (name == "child" && place == page).then_some(Fault::Failed));
            },
        ),
        (
            "a frame that does not say what follows",
            read(100, 20),
            false,
            |fake, page| {
                let frame = fake.add(Some(page), "group", "", |_| {});
                fake.hook(move |_, name, place| (name == "sibling" && place == frame).then_some(Fault::Failed));
            },
        ),
    ];
    for (case, read, shown, below) in cases {
        let mut bench = Bench::new();
        let page = bench.fake.add(Some(0), "document", "Page", |item| {
            item.facts.offers.text = true;
            item.text = Some("Name Pin \u{2022}\u{2022}\u{2022}\u{2022}".into());
        });
        below(&bench.fake, page);
        let list = bench.list(read).unwrap();
        assert_eq!(list["elements"][1]["role"], "document", "{case}");
        assert_eq!(list["elements"][1]["value"].is_string(), shown, "{case}");
        assert_eq!(bench.fake.log().contains(&format!("text {page}")), shown, "{case}");
        assert_eq!(list.to_string().contains('\u{2022}'), shown, "{case}");
    }
}

#[test]
fn a_list_ends_at_its_limits_and_says_so() {
    let mut bench = Bench::new();
    let mut parent = 0;
    for level in 0..5 {
        parent = bench.fake.add(Some(parent), "list", &format!("{level}"), |_| {});
    }
    bench.fake.field("Long", "äöü and more");
    let read = |elements: u32, depth: u32, text: u32| {
        json!({"maxElements": elements, "maxDepth": depth,
        "maxText": text, "offscreen": false})
    };
    let list = bench.list(read(3, 20, 10)).unwrap();
    assert_eq!((names(&list).len(), &list["stopReasons"]), (3, &json!(["elements"])));
    let list = bench.list(read(100, 2, 3)).unwrap();
    assert_eq!((names(&list).len(), &list["stopReasons"]), (4, &json!(["depth"])));
    let field = &list["elements"][3];
    assert_eq!((&field["value"], &field["truncated"]), (&json!("äöü"), &json!(true)));
    assert_eq!(field["actions"], json!([]), "text that was not shown is not replaced");
    let list = bench.list(read(100, 0, 0)).unwrap();
    assert_eq!((names(&list).len(), &list["stopReasons"]), (1, &json!(["depth"])));
    // Time: every call takes a while.
    let clock = bench.clock.clone();
    bench.fake.hook(move |_, _, _| {
        clock.advance(SECOND);
        None
    });
    let list = bench.list(all()).unwrap();
    assert_eq!(list["stopReasons"], json!(["time"]));
    assert!((1..5).contains(&names(&list).len()));
    for (key, value) in [
        ("maxElements", json!(0)),
        ("maxElements", json!(2001)),
        ("maxDepth", json!(129)),
        ("maxText", json!(20_001)),
        ("offscreen", json!(1)),
        ("more", json!(1)),
    ] {
        let mut read = all();
        read[key] = value;
        assert_eq!(bench.list(read).unwrap_err().code, Code::InvalidRequest, "{key}");
    }
}

#[test]
fn a_program_that_repeats_itself_or_fails_in_part_cannot_hold_the_reader() {
    let mut bench = Bench::new();
    let one = bench.fake.button("One");
    bench.fake.button("Two");
    // The second one says that it is the first one.
    bench.fake.change(2, |item| item.facts.id = vec![42, 1]);
    let list = bench.list(all()).unwrap();
    assert_eq!((names(&list).len(), &list["stopReasons"]), (2, &json!(["unreadable"])));
    bench.fake.change(2, |item| item.facts.id = vec![42, 2]);
    bench
        .fake
        .hook(move |_, name, place| (name == "child" && place == one).then_some(Fault::Failed));
    let list = bench.list(all()).unwrap();
    assert_eq!((names(&list).len(), &list["stopReasons"]), (3, &json!(["unreadable"])));
    // Endless siblings without an identity.
    let mut bench = Bench::new();
    bench.fake.hook(|fake, name, _| {
        if name == "sibling" {
            fake.add(Some(0), "group", "", |item| item.facts.id.clear());
        }
        None
    });
    bench.fake.button("One");
    let list = bench.list(all()).unwrap();
    assert_eq!((names(&list).len(), &list["stopReasons"]), (2, &json!(["elements"])));
}

#[test]
fn every_action_reaches_its_element_once_and_is_checked_afterwards() {
    let mut bench = Bench::new();
    let button = bench.fake.button("Send");
    let toggle = bench.fake.add(Some(0), "checkbox", "Wrap", |item| {
        item.facts.offers.toggle = true;
        item.facts.checked = Some(Checked::Off);
    });
    let item = bench.fake.add(Some(0), "tree_item", "Folder", |item| {
        item.facts.offers.select = true;
        item.facts.offers.expand = true;
        item.facts.offers.scroll = true;
        item.facts.selected = Some(false);
        item.facts.expansion = Some(Expansion::Collapsed);
    });
    let reply = bench.act(button, "invoke").unwrap();
    assert_eq!(reply["target"], bench.target);
    assert_eq!(
        (&reply["dispatch"], &reply["cleanup"]),
        (&json!("dispatched"), &json!("complete"))
    );
    assert_eq!(
        (&reply["errorCode"], &reply["action"]),
        (&Value::Null, &json!("invoke"))
    );
    // Nobody can see from outside what a button did.
    assert_eq!(reply["confirmation"], "unavailable");
    assert_eq!(reply["foregroundChanged"], false);
    assert_eq!(
        (&reply["element"]["number"], &reply["element"]["name"]),
        (&json!(1), &json!("Send"))
    );
    for (place, action) in [
        (toggle, "toggle"),
        (item, "select"),
        (item, "expand"),
        (item, "collapse"),
        (item, "scroll_into_view"),
    ] {
        let reply = bench.act(place, action).unwrap();
        assert_eq!(
            (&reply["dispatch"], &reply["confirmation"]),
            (&json!("dispatched"), &json!("confirmed")),
            "{action}"
        );
    }
    assert_eq!(
        bench.fake.log(),
        [
            "invoke 1",
            "toggle 2",
            "select 3",
            "expand 3",
            "collapse 3",
            "scroll_into_view 3"
        ]
    );
    // A capture right after it has to wait for the new picture.
    assert!(bench.last_input.settle(&bench.clock.request(SECOND).0).unwrap());
    assert_eq!(bench.screen.0.borrow().log, ["lease", "release"].repeat(6));
}

#[test]
fn text_is_replaced_only_if_it_was_completely_seen_and_is_still_the_same() {
    let mut bench = Bench::new();
    let field = bench.fake.field("Subject", "Hello");
    let reply = bench.act_after(field, "set_value", Some("Bye\r\nnow"), |_| {}).unwrap();
    assert_eq!(
        (&reply["confirmation"], &reply["element"]["value"]),
        (&json!("confirmed"), &json!("Bye\r\nnow"))
    );
    assert!(bench.act_after(field, "set_value", Some(""), |_| {}).is_ok());
    // The person typed meanwhile.
    let typed = |fake: &Fake| fake.change(field, |item| item.text = Some("mine".into()));
    let refused = bench.act_after(field, "set_value", Some("theirs"), typed).unwrap_err();
    assert_eq!((refused.code, refused.effect), (Code::StaleTarget, Effect::None));
    let locked = |fake: &Fake| fake.change(field, |item| item.facts.read_only = None);
    let refused = bench.act_after(field, "set_value", Some("theirs"), locked).unwrap_err();
    assert_eq!(refused.code, Code::InputUnavailable);
    assert_eq!(bench.fake.pane().items[field].text.as_deref(), Some("mine"));
    // The program shortens what it gets.
    bench.fake.change(field, |item| item.facts.read_only = Some(false));
    bench.fake.hook(move |fake, name, _| {
        if name == "refresh" && fake.pane().items[field].text.as_deref() == Some("too long") {
            fake.change(field, |item| item.text = Some("too".into()));
        }
        None
    });
    let reply = bench.act_after(field, "set_value", Some("too long"), |_| {}).unwrap();
    assert_eq!(
        (&reply["dispatch"], &reply["confirmation"]),
        (&json!("dispatched"), &json!("unavailable"))
    );
}

#[test]
fn an_element_that_is_not_the_approved_one_any_more_is_left_alone() {
    type Change = fn(&Fake);
    let cases: [(&str, Change, Code); 15] = [
        (
            "gone",
            |fake| fake.change(1, |item| item.gone = true),
            Code::StaleTarget,
        ),
        // A list that scrolls gives its rows other content.
        (
            "name",
            |fake| fake.change(1, |item| item.facts.name = "Delete".into()),
            Code::StaleTarget,
        ),
        (
            "role",
            |fake| fake.change(1, |item| item.facts.role = "link"),
            Code::StaleTarget,
        ),
        (
            "key",
            |fake| fake.change(1, |item| item.facts.key = "b".into()),
            Code::StaleTarget,
        ),
        (
            "id",
            |fake| fake.change(1, |item| item.facts.id = vec![1]),
            Code::StaleTarget,
        ),
        (
            "process",
            |fake| fake.change(1, |item| item.facts.pid = 8),
            Code::StaleTarget,
        ),
        (
            "checked",
            |fake| fake.change(1, |item| item.facts.checked = Some(Checked::On)),
            Code::StaleTarget,
        ),
        (
            "moved out",
            |fake| fake.change(1, |item| item.parent = None),
            Code::StaleTarget,
        ),
        (
            "disabled",
            |fake| fake.change(1, |item| item.facts.enabled = Some(false)),
            Code::InputUnavailable,
        ),
        (
            "no answer",
            |fake| fake.hook(|_, name, _| (name == "refresh").then_some(Fault::Slow)),
            Code::ObservationUnavailable,
        ),
        ("protected", |fake| fake.pane().protected = None, Code::InputUnavailable),
        ("blocked", |fake| fake.pane().usable = false, Code::InputUnavailable),
        (
            "rights",
            |fake| fake.pane().higher = vec![(7, Some(false))],
            Code::InputUnavailable,
        ),
        (
            "unknown rights",
            |fake| fake.pane().higher = vec![(7, None)],
            Code::InputUnavailable,
        ),
        (
            "window",
            |fake| fake.change(0, |item| item.facts.window = None),
            Code::ObservationUnavailable,
        ),
    ];
    for (name, change, code) in cases {
        let mut bench = Bench::new();
        bench.fake.add(Some(0), "checkbox", "Wrap", |item| {
            item.facts.offers.toggle = true;
            item.facts.checked = Some(Checked::Off);
        });
        let refused = bench.act_after(1, "toggle", None, change).unwrap_err();
        assert_eq!((refused.code, refused.effect), (code, Effect::None), "{name}");
        assert!(bench.untouched(), "{name}");
    }
    // The window itself ended.
    let mut bench = Bench::new();
    bench.fake.button("Send");
    let directory = bench.directory.clone();
    let refused = bench
        .act_after(1, "invoke", None, move |_| directory.destroy(APP))
        .unwrap_err();
    assert_eq!(refused.code, Code::StaleTarget);
    assert!(bench.untouched());
}

#[test]
fn a_control_of_another_program_in_the_window_needs_its_rights_too() {
    let mut bench = Bench::new();
    let button = bench.fake.button("Hosted");
    bench.fake.change(button, |item| item.facts.pid = 9);
    bench.fake.pane().higher = vec![(9, Some(false))];
    assert_eq!(bench.act(button, "invoke").unwrap_err().code, Code::InputUnavailable);
    bench.fake.pane().higher.clear();
    assert!(bench.act(button, "invoke").is_ok());
}

#[test]
fn only_the_last_list_of_a_window_can_be_used() {
    let mut bench = Bench::new();
    bench.fake.button("Send");
    let old = bench.list(all()).unwrap()["snapshot"].clone();
    let new = bench.list(all()).unwrap()["snapshot"].clone();
    let wanted = |snapshot: &Value, element: u32| json!({"snapshot": snapshot, "element": element, "action": "invoke"});
    assert_eq!(bench.begin(&wanted(&old, 1)).unwrap_err().code, Code::SnapshotExpired);
    assert_eq!(bench.begin(&wanted(&new, 7)).unwrap_err().code, Code::StaleTarget);
    assert_eq!(
        bench.begin(&wanted(&json!("elements:0"), 1)).unwrap_err().code,
        Code::SnapshotExpired
    );
    // A failed read also ends the old list.
    bench.fake.pane().protected = Some(true);
    assert_eq!(bench.list(all()).unwrap_err().code, Code::ObservationUnavailable);
    bench.fake.pane().protected = Some(false);
    bench.fake.hook(|_, name, _| (name == "root").then_some(Fault::Slow));
    assert_eq!(bench.list(all()).unwrap_err().code, Code::ObservationUnavailable);
    bench.fake.hook(|_, _, _| None);
    assert_eq!(bench.begin(&wanted(&new, 1)).unwrap_err().code, Code::SnapshotExpired);
    assert!(bench.untouched());
}

#[test]
fn an_approval_is_used_once_and_only_with_its_own_fields() {
    let mut bench = Bench::new();
    let field = bench.fake.field("Subject", "Hello");
    let snapshot = bench.list(all()).unwrap()["snapshot"].clone();
    let good = json!({"snapshot": snapshot, "element": field, "action": "set_value", "value": "x"});
    for (key, value) in [
        ("action", json!("invoke")),
        ("action", json!("close")),
        ("value", Value::Null),
        ("value", json!("\0")),
        ("value", json!("x".repeat(10_001))),
        ("element", json!(-1)),
        ("element", json!(1.5)),
        ("snapshot", json!("")),
        ("more", json!(1)),
    ] {
        let mut bad = good.clone();
        bad[key] = value;
        let code = bench.begin(&bad).unwrap_err().code;
        assert!(
            matches!(code, Code::InvalidRequest | Code::UnsupportedOperation),
            "{key}"
        );
    }
    let operation = bench.begin(&good).unwrap();
    // Neither a gesture nor a second time.
    let gesture = json!({"operation": operation, "step": 1, "command": {"kind": "pointer_sequence",
        "primitiveId": "element", "target": bench.target, "foreground": false}});
    assert_eq!(
        bench.call(Method::Execute, &gesture, SECOND).unwrap_err().code,
        Code::InvalidRequest
    );
    let read = json!({"operation": operation, "target": bench.target, "read": all()});
    assert_eq!(
        bench.call(Method::Elements, &read, SECOND).unwrap_err().code,
        Code::InvalidRequest
    );
    assert!(bench.execute(&operation).is_ok());
    assert_eq!(bench.execute(&operation).unwrap_err().code, Code::InvalidRequest);
    assert!(bench.finish(&operation));
    assert_eq!(
        bench.fake.log().iter().filter(|entry| *entry == "set_value 1").count(),
        1
    );
    // The contracts of a gesture do not belong here, nor does a click.
    for (intent, contract) in [("element", true), ("click", false)] {
        let mut params = json!({"mode": "write", "target": bench.target,
            "intent": {"kind": intent, "parameters": good}});
        if contract {
            params["dispatchEvidence"] = json!("v1");
        }
        assert_eq!(
            bench.call(Method::Begin, &params, SECOND).unwrap_err().code,
            Code::InvalidRequest
        );
    }
}

#[test]
fn a_locked_desktop_or_a_closed_lid_allows_no_action() {
    let mut bench = Bench::new();
    bench.fake.button("Send");
    bench.screen.0.borrow_mut().asleep = true;
    assert!(bench.list(all()).is_ok());
    assert_eq!(bench.act(1, "invoke").unwrap_err().code, Code::InputUnavailable);
    bench.screen.0.borrow_mut().interactive = false;
    assert_eq!(bench.list(all()).unwrap_err().code, Code::DesktopUnavailable);
    assert!(bench.untouched());
}

#[test]
fn no_action_brings_a_window_to_the_front_unnoticed() {
    let mut bench = Bench::new();
    let field = bench.fake.field("Subject", "");
    bench.fake.change(field, |item| item.facts.focusable = Some(true));
    assert_eq!(bench.act(field, "focus").unwrap_err().code, Code::InputUnavailable);
    bench.fake.pane().front = Some(APP);
    let reply = bench.act(field, "focus").unwrap();
    assert_eq!(
        (&reply["confirmation"], &reply["foregroundChanged"]),
        (&json!("confirmed"), &json!(false))
    );
    // Some programs do it by themselves.
    bench.fake.pane().front = Some(Hwnd(90));
    let button = bench.fake.button("Send");
    bench.fake.hook(|fake, name, _| {
        if name == "act" {
            fake.pane().front = Some(APP);
        }
        None
    });
    let list = bench.list(all()).unwrap();
    assert_eq!(list["elements"][2]["number"], button);
    assert_eq!(bench.act(button, "invoke").unwrap()["foregroundChanged"], true);
}

#[test]
fn a_classic_menu_is_shown_but_never_used() {
    let mut bench = Bench::new();
    for framework in ["Win32", "", "WPF"] {
        bench.fake.add(Some(0), "menu_item", "File", |item| {
            item.facts.framework = framework.into();
            item.facts.offers.invoke = true;
            item.facts.offers.expand = true;
            item.facts.expansion = Some(Expansion::Collapsed);
        });
    }
    let list = bench.list(all()).unwrap();
    let actions = |place: usize| &list["elements"][place]["actions"];
    assert_eq!(
        [actions(1), actions(2), actions(3)],
        [&json!([]), &json!([]), &json!(["invoke", "expand"])]
    );
    assert_eq!(bench.act(1, "invoke").unwrap_err().code, Code::InputUnavailable);
}

#[test]
fn no_answer_to_an_action_is_unknown_and_a_refusal_is_not() {
    for (fault, dispatch, code) in [
        (Fault::Refused, "notDispatched", "input_unavailable"),
        (Fault::Slow, "unknown", "execution_unknown"),
        (Fault::Failed, "unknown", "execution_unknown"),
        // The dialog closed, and its button with it.
        (Fault::Gone, "unknown", "execution_unknown"),
    ] {
        let mut bench = Bench::new();
        let button = bench.fake.button("Send");
        bench.fake.hook(move |_, name, _| (name == "act").then_some(fault));
        let reply = bench.act(button, "invoke").unwrap();
        assert_eq!(
            (&reply["dispatch"], &reply["errorCode"]),
            (&json!(dispatch), &json!(code))
        );
        assert_eq!(
            (&reply["confirmation"], &reply["cleanup"]),
            (&json!("unavailable"), &json!("complete"))
        );
    }
}

/// Blocks one call until the test lets it go, and says when it got there.
fn block(fake: &Fake, at: &'static str) -> (mpsc::Receiver<()>, mpsc::Sender<()>) {
    let (arrived, seen) = mpsc::channel();
    let (go, wait) = mpsc::channel::<()>();
    fake.hook(move |_, name, _| {
        if name == at {
            let _ = arrived.send(());
            let _ = wait.recv();
        }
        None
    });
    (seen, go)
}

#[test]
fn a_program_that_hangs_costs_its_list_but_not_the_driver() {
    let mut bench = Bench::new();
    bench.fake.button("Send");
    let kept = bench.list(all()).unwrap()["snapshot"].clone();
    let (seen, go) = block(&bench.fake, "child");
    let clock = bench.clock.clone();
    let waits = std::thread::spawn(move || {
        seen.recv().unwrap();
        clock.advance(7 * SECOND);
    });
    let begin = json!({"mode": "read", "target": bench.target, "intent": {"kind": "read", "parameters": {}}});
    let operation = bench.call(Method::Begin, &begin, 6 * SECOND).unwrap()["operation"].clone();
    let params = json!({"operation": operation, "target": bench.target, "read": all()});
    let failure = bench.call(Method::Elements, &params, 6 * SECOND).unwrap_err();
    assert_eq!((failure.code, failure.effect), (Code::DeadlineExceeded, Effect::None));
    waits.join().unwrap();
    // The lists went with the thread. A new one starts from nothing.
    bench.fake.hook(|_, _, _| None);
    let parameters = json!({"snapshot": kept, "element": 1, "action": "invoke"});
    assert_eq!(bench.begin(&parameters).unwrap_err().code, Code::SnapshotExpired);
    assert!(bench.list(all()).is_ok());
    drop(go);
    assert!(bench.untouched());
}

#[test]
fn an_action_that_hangs_ends_the_driver_and_a_stop_before_it_sends_nothing() {
    // Stopped while the action is on its way: nobody knows, so only the end
    // of the process helps.
    let stop = |at: &'static str| {
        let mut bench = Bench::new();
        bench.fake.button("Send");
        let snapshot = bench.list(all()).unwrap()["snapshot"].clone();
        let parameters = json!({"snapshot": snapshot, "element": 1, "action": "invoke"});
        let operation = bench.begin(&parameters).unwrap();
        let (seen, go) = block(&bench.fake, at);
        let cancel = Cancel::default();
        let stopping = cancel.clone();
        let stopper = std::thread::spawn(move || {
            seen.recv().unwrap();
            stopping.set();
        });
        let request = bench.clock.request(SECOND).0;
        let request =
            crate::desktop_driver::request::Request::new(Arc::new(bench.clock.clone()), cancel, request.remaining());
        let params = json!({"operation": operation, "step": 1, "command": {"kind": "element_action",
            "primitiveId": "element", "target": bench.target, "foreground": false}});
        let failure = bench.session.perform(Method::Execute, &params, &request).unwrap_err();
        stopper.join().unwrap();
        // Now the program answers after all. Wait until the thread that was
        // left behind has ended: what it did not do by then it never does.
        let holders = bench.fake.holders();
        drop(go);
        let end = Instant::now() + 20 * SECOND;
        while bench.fake.holders() >= holders {
            assert!(Instant::now() < end, "the thread that was left behind still runs");
            std::thread::sleep(Duration::from_millis(1));
        }
        let clean = bench.finish(&operation);
        let retired = matches!(
            bench.list(all()),
            Err(Failure {
                code: Code::ExecutionUnknown,
                ..
            })
        );
        (failure.code, failure.effect, clean, retired, bench.fake.log())
    };
    assert_eq!(
        stop("act"),
        (Code::Cancelled, Effect::Possible, false, true, vec!["invoke 1".into()])
    );
    assert_eq!(stop("refresh"), (Code::Cancelled, Effect::None, true, false, vec![]));
}

#[test]
fn a_request_that_gave_up_and_an_action_cannot_both_be_first() {
    let clock = Manual::new();
    let request = clock.request(SECOND).0;
    let gate = Gate::default();
    assert!(!gate.close());
    assert!(gate.enter(&request).is_err());
    assert_eq!(request.effect(), Effect::None);
    let gate = Gate::default();
    assert!(gate.enter(&request).is_ok());
    assert!(gate.enter(&request).is_err(), "once");
    assert!(gate.close());
    gate.leave();
    assert!(!gate.close());
    clock.advance(SECOND);
    let late = clock.request(Duration::ZERO).0;
    let gate = Gate::default();
    assert!(gate.enter(&late).is_err());
    assert_eq!(late.effect(), Effect::None);
    assert!(!gate.close(), "nothing was sent, so nothing can still happen");
}

#[test]
fn threads_that_hang_are_not_collected_without_end() {
    let mut bench = Bench::new();
    let mut held = Vec::new();
    for _ in 0..4 {
        let (seen, go) = block(&bench.fake, "root");
        held.push(go);
        let clock = bench.clock.clone();
        let late = std::thread::spawn(move || {
            // Any earlier, and the request would end without a thread.
            seen.recv().unwrap();
            clock.advance(7 * SECOND);
        });
        assert_eq!(bench.list(all()).unwrap_err().code, Code::DeadlineExceeded);
        late.join().unwrap();
    }
    bench.fake.hook(|_, _, _| None);
    assert_eq!(bench.list(all()).unwrap_err().code, Code::ObservationUnavailable);
}

#[test]
fn a_place_the_person_saw_binds_the_action() {
    let mut bench = Bench::new();
    bench.fake.button("Send");
    let snapshot = bench.list(all()).unwrap()["snapshot"].clone();
    let wanted = |rect: Value| json!({"snapshot": snapshot, "element": 1, "action": "invoke", "rect": rect});
    for bad in [
        json!(null),
        json!([1, 2, 3]),
        json!([1, 2, 3, 4.5]),
        json!([1, 2, 3, i64::MAX]),
    ] {
        assert_eq!(bench.begin(&wanted(bad)).unwrap_err().code, Code::InvalidRequest);
    }
    let elsewhere = bench.begin(&wanted(json!([10, 21, 30, 40])));
    assert_eq!(elsewhere.unwrap_err().code, Code::StaleTarget);
    // It moves after the first look, right before the action.
    let operation = bench.begin(&wanted(json!([10, 20, 30, 40]))).unwrap();
    bench.fake.change(1, |item| item.facts.rect = Some([10, 60, 30, 40]));
    assert_eq!(bench.execute(&operation).unwrap_err().code, Code::StaleTarget);
    assert!(bench.finish(&operation));
    assert!(bench.untouched());
    bench.fake.change(1, |item| item.facts.rect = Some([10, 20, 30, 40]));
    let operation = bench.begin(&wanted(json!([10, 20, 30, 40]))).unwrap();
    assert!(bench.execute(&operation).is_ok());
    assert!(bench.finish(&operation));
    assert_eq!(bench.fake.log(), ["invoke 1"]);
}

#[test]
fn an_element_that_is_there_twice_gets_nothing() {
    let mut bench = Bench::new();
    bench.fake.button("Send");
    let snapshot = bench.list(all()).unwrap()["snapshot"].clone();
    let rect = json!([10, 20, 30, 40]);
    let wanted = |action: &str| json!({"snapshot": snapshot, "element": 1, "action": action, "rect": rect});
    let operation = bench.begin(&wanted("invoke")).unwrap();
    let twin = bench.fake.button("Send");
    assert_eq!(bench.execute(&operation).unwrap_err().code, Code::StaleTarget);
    assert!(bench.finish(&operation));
    for action in ["invoke", "prove"] {
        assert_eq!(bench.begin(&wanted(action)).unwrap_err().code, Code::StaleTarget);
    }
    assert!(bench.untouched());
    // The same words somewhere else are another button.
    bench.fake.change(twin, |item| item.facts.rect = Some([10, 80, 30, 40]));
    let operation = bench.begin(&wanted("invoke")).unwrap();
    assert!(bench.execute(&operation).is_ok());
    assert!(bench.finish(&operation));
    assert_eq!(bench.fake.log(), ["invoke 1"]);
}

#[test]
fn a_proof_changes_nothing_and_runs_nothing() {
    let mut bench = Bench::new();
    let field = bench.fake.field("Subject", "Hello");
    let snapshot = bench.list(all()).unwrap()["snapshot"].clone();
    let proof = |more: Value| {
        let mut wanted = json!({"snapshot": snapshot, "element": field, "action": "prove"});
        wanted
            .as_object_mut()
            .unwrap()
            .extend(more.as_object().unwrap().clone());
        wanted
    };
    assert_eq!(
        bench.begin(&proof(json!({"value": "x"}))).unwrap_err().code,
        Code::InvalidRequest
    );
    assert_eq!(
        bench.begin(&proof(json!({"focused": 1}))).unwrap_err().code,
        Code::InvalidRequest
    );
    // The focus counts only if it is asked for.
    let focused = json!({"focused": true, "rect": [10, 20, 30, 40]});
    assert_eq!(
        bench.begin(&proof(focused.clone())).unwrap_err().code,
        Code::InputUnavailable
    );
    let operation = bench.begin(&proof(json!({}))).unwrap();
    assert_eq!(bench.execute(&operation).unwrap_err().code, Code::InvalidRequest);
    assert!(bench.finish(&operation));
    bench.fake.change(field, |item| item.facts.focused = Some(true));
    let operation = bench.begin(&proof(focused.clone())).unwrap();
    assert!(bench.finish(&operation));
    type Change = fn(&mut super::fake::Item);
    let changes: [(Change, Code); 4] = [
        (|item| item.facts.password = Some(true), Code::StaleTarget),
        (|item| item.facts.name = "Password".into(), Code::StaleTarget),
        (|item| item.facts.enabled = Some(false), Code::InputUnavailable),
        (|item| item.facts.offscreen = Some(true), Code::InputUnavailable),
    ];
    for (change, code) in changes {
        let before = bench.fake.pane().items[field].facts.clone();
        bench.fake.change(field, change);
        assert_eq!(bench.begin(&proof(focused.clone())).unwrap_err().code, code);
        bench.fake.change(field, |item| item.facts = before);
        assert!(bench
            .begin(&proof(focused.clone()))
            .is_ok_and(|operation| bench.finish(&operation)));
    }
    assert!(bench.untouched());
}
