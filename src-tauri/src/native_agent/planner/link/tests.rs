//! A server on this PC that keeps its connections, as hosted ones do. No real address, key or window.
use super::super::{cloud, local, Planner, Turn};
use super::*;
use crate::{
    backend::AgentBackend,
    model_ref::ModelRef,
    native_agent::{
        background_drive::MULTI_EDITOR_BAR,
        desktop::WindowImage,
        fake_model::{keep, says, window, Line, Then, PORT},
        hosted, tally, Backend,
    },
    providers,
    proxy::{tests::pretend, Manual},
};
use serde_json::{json, Value};
use std::sync::{atomic::AtomicBool, mpsc, Arc};

const WAIT: Duration = Duration::from_secs(20);

fn launch(model: &str, args: &[&str], port: u16) -> Invocation {
    let mut env: Vec<_> = ModelRef::parse(model).unwrap().env().into();
    if model.starts_with("custom/") {
        env.push((
            providers::ADDRESS_VARIABLE.into(),
            format!("http://127.0.0.1:{port}/v1"),
        ));
    }
    PORT.set(Some(port));
    Invocation {
        program: Default::default(),
        cwd: "absent".into(),
        args: std::iter::once(&"--native-agent")
            .chain(args)
            .map(|arg| arg.to_string())
            .collect(),
        env,
    }
}

fn stay(content: Value) -> Then {
    Then::Stay(says("custom", &content).1)
}

/// The bar with one worker, as the page talks to it.
struct Bar {
    worker: Backend,
    events: mpsc::Receiver<Value>,
}

impl Bar {
    fn new(launch: &Invocation) -> Self {
        let (out, events) = mpsc::channel();
        let emit = move |line: String| {
            let _ = out.send(serde_json::from_str(&line).unwrap());
        };
        let worker = Backend::start_scoped(launch, emit, || {}, None, Some(Arc::new(|_| false))).unwrap();
        Self { worker, events }
    }

    fn send(&mut self, mut command: Value) {
        command["dir"] = json!("command");
        self.worker.send(&command.to_string()).unwrap();
    }

    fn until(&self, kinds: &[&str]) -> Value {
        loop {
            let event = self.events.recv_timeout(WAIT).unwrap();
            if kinds.iter().any(|kind| event["type"] == *kind) {
                return event;
            }
        }
    }

    /// The person sends one request, and Vayun asks whether it may go out.
    fn asks(&mut self, text: &str, before: Option<(&str, &str)>) -> Value {
        if let Some((request, summary)) = before {
            self.send(json!({"type":"set_mode","mode":"act"}));
            self.send(
                json!({"type":"follow_up","task":"t","text":text,"previous_request":request,
                "previous_summary":summary,"ui":["confirm_picture"]}),
            );
        } else {
            self.send(json!({"type":"start","task":"t","mode":"act","text":text,"ui":["confirm_picture"]}));
        }
        let ask = self.until(&["confirm", "failed", "done", "stopped"]);
        assert_eq!(ask["type"], "confirm", "{ask}");
        ask["id"].clone()
    }

    fn told(&mut self, text: &str, before: Option<(&str, &str)>) -> Value {
        let id = self.asks(text, before);
        self.send(json!({"type":"answer","task":"t","id":id,"allow":true}));
        self.until(&["failed", "done", "stopped"])
    }
}

/// The counts that docs and reports name. `--nocapture` shows them.
fn count(name: &str, line: &Line) {
    println!(
        "VAYUN_COST {name}: {} requests, {} connections, {} bytes sent, {} received",
        line.sent.len(),
        line.connections,
        line.bytes[0],
        line.bytes[1]
    );
}

const LOCAL: (&str, &[&str]) = ("ollama/offline-check", &["--local-act"]);
const HOSTED: (&str, &[&str]) = ("custom/offline-check", &["--cloud-bar"]);
const ONE: &str = "What is two plus two?";
const TWO: &str = "And plus two?";

#[test]
fn the_next_request_of_a_conversation_goes_over_the_same_connection() {
    for (name, (model, args)) in [("local", LOCAL), ("hosted", HOSTED)] {
        let (port, server) = keep(vec![stay(json!({"done":"Four"})), stay(json!({"done":"Six"}))]);
        let mut bar = Bar::new(&launch(model, args, port));
        assert_eq!(bar.told(ONE, None)["summary"], "Four");
        assert_eq!(bar.told(TWO, Some((ONE, "Four")))["summary"], "Six");
        // The worker is replaced or ends, as for another model, another mode and Private mode.
        drop(bar);
        let line = server.join().unwrap();
        count(&format!("two tasks, {name}"), &line);
        assert_eq!(line.used(), [0, 0], "{name}");
    }
}

/// The connection waits for a follow-up. What a task kept for its pictures does not wait with it.
#[test]
fn only_the_connection_stays_after_a_task() {
    let counted = tally::begin();
    let (port, server) = keep(vec![stay(json!({"done":"Four"})), stay(json!({"done":"Six"}))]);
    let mut bar = Bar::new(&launch(LOCAL.0, LOCAL.1, port));
    let id = bar.asks(ONE, None);
    std::thread::sleep(Duration::from_millis(200));
    // The driver of this task is up, or on its way.
    tally::take(&counted);
    bar.send(json!({"type":"answer","task":"t","id":id,"allow":true}));
    bar.until(&["done"]);
    let rested = || counted.lock().unwrap().idle.contains_key("rest");
    let end = Instant::now() + WAIT;
    while !rested() {
        assert!(Instant::now() < end, "the reader of text waits with the connection");
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(bar.told(TWO, Some((ONE, "Four")))["summary"], "Six");
    drop(bar);
    tally::join(None);
    assert_eq!(server.join().unwrap().used(), [0, 0]);
    assert!(tally::take(&counted).all_ended());
}

/// While the question of a follow-up is open, a driver is ready and the last connection waits. Both go at once, not
/// with the worker, and the follow-up was never sent.
#[test]
fn a_stop_and_private_mode_let_go_of_the_driver_and_the_connection_that_wait() {
    for end in [
        json!({"type":"stop","task":"t"}),
        json!({"type":"private_mode","on":true}),
    ] {
        let counted = tally::begin();
        let (port, server) = keep(vec![stay(json!({"done":"Four"}))]);
        let mut bar = Bar::new(&launch(LOCAL.0, LOCAL.1, port));
        bar.told(ONE, None);
        bar.asks(TWO, Some((ONE, "Four")));
        let wait = |what: &str, done: &dyn Fn() -> bool| {
            let limit = Instant::now() + WAIT;
            while !done() {
                assert!(Instant::now() < limit, "{what} {end}");
                std::thread::sleep(Duration::from_millis(5));
            }
        };
        wait("a driver for each question", &|| counted.lock().unwrap().starts() == 2);
        assert!(!server.is_finished(), "the connection waits");
        bar.send(end.clone());
        wait("the connection stays open", &|| server.is_finished());
        assert!(tally::take(&counted).all_ended(), "{end}");
        assert_eq!(server.join().unwrap().used(), [0]);
        drop(bar);
        tally::join(None);
    }
}

#[test]
fn a_new_conversation_a_stop_and_a_failure_begin_with_a_new_connection() {
    let four = || stay(json!({"done":"Four"}));
    for (model, args) in [LOCAL, HOSTED] {
        // The page begins again.
        let (port, server) = keep(vec![four(), four()]);
        let mut bar = Bar::new(&launch(model, args, port));
        bar.told(ONE, None);
        bar.told(ONE, None);
        drop(bar);
        assert_eq!(server.join().unwrap().used(), [0, 1]);

        // Stop, while the question of the second request is open.
        let (port, server) = keep(vec![four(), four()]);
        let mut bar = Bar::new(&launch(model, args, port));
        bar.told(ONE, None);
        bar.asks(TWO, Some((ONE, "Four")));
        bar.send(json!({"type":"stop","task":"t"}));
        bar.until(&["stopped"]);
        assert_eq!(bar.told("And now?", Some((TWO, "Stopped")))["summary"], "Four");
        drop(bar);
        assert_eq!(server.join().unwrap().used(), [0, 1]);

        // The page tells of a stop that came just after the end.
        let (port, server) = keep(vec![four(), four()]);
        let mut bar = Bar::new(&launch(model, args, port));
        bar.told(ONE, None);
        bar.send(json!({"type":"stop","task":"t"}));
        assert_eq!(bar.told(TWO, Some((ONE, "Stopped")))["summary"], "Four");
        drop(bar);
        assert_eq!(server.join().unwrap().used(), [0, 1]);

        // An answer that Vayun cannot use.
        let (port, server) = keep(vec![stay(json!({"done":7})), four()]);
        let mut bar = Bar::new(&launch(model, args, port));
        let failed = bar.told(ONE, None);
        assert_eq!(failed["type"], "failed");
        bar.told(TWO, Some((ONE, failed["reason"].as_str().unwrap())));
        drop(bar);
        assert_eq!(server.join().unwrap().used(), [0, 1]);
    }
}

#[test]
fn a_connection_that_the_server_closed_is_replaced_and_no_request_goes_out_twice() {
    let six = || stay(json!({"done":"Six"}));
    for (model, args) in [LOCAL, HOSTED] {
        // The request never left on the closed one, so it arrives once. The server hangs up at once, or while nothing
        // here looks at the connection.
        for quiet in [0, 300] {
            let four = says("custom", &json!({"done":"Four"})).1;
            let quiet = Duration::from_millis(quiet);
            let (port, server) = keep(vec![Then::Leave(four, quiet), six()]);
            let mut bar = Bar::new(&launch(model, args, port));
            bar.told(ONE, None);
            std::thread::sleep(quiet * 2);
            assert_eq!(bar.told(TWO, Some((ONE, "Four")))["summary"], "Six", "{quiet:?}");
            drop(bar);
            assert_eq!(server.join().unwrap().used(), [0, 1]);
        }

        // This one arrived. Only the person can send it again.
        let (port, server) = keep(vec![stay(json!({"done":"Four"})), Then::Drop]);
        let mut bar = Bar::new(&launch(model, args, port));
        bar.told(ONE, None);
        assert_eq!(bar.told(TWO, Some((ONE, "Four")))["type"], "failed");
        drop(bar);
        assert_eq!(server.join().unwrap().used(), [0, 0]);
    }
}

#[test]
fn another_key_or_proxy_gets_another_client() {
    let (port, server) = keep((0..6).map(|_| Then::Stay("{}".into())).collect());
    let to = Destination::Local(format!("http://127.0.0.1:{port}/v1").parse().unwrap());
    let link = Link::new(&to);
    let go = AtomicBool::new(false);
    let send = |key: Option<&str>| {
        let sent = link.run(async {
            let post = link
                .client_for(key)
                .unwrap()
                .post(format!("http://127.0.0.1:{port}/v1"));
            local(post.json(&json!({})), &go).await
        });
        sent.unwrap().unwrap();
    };
    send(Some("made up phrase"));
    send(Some("made up phrase"));
    send(Some("other made up phrase"));
    send(None);
    let through = pretend(
        &[("HTTPS_PROXY", "http://user:made-up@proxy.example:8080")],
        Manual::default(),
    );
    send(None);
    drop(through);
    let _other = pretend(
        &[("HTTPS_PROXY", "http://user:changed@proxy.example:8080")],
        Manual::default(),
    );
    send(None);
    drop(link);
    assert_eq!(server.join().unwrap().used(), [0, 0, 1, 2, 3, 4]);
}

/// Windows looks a name up for as long as it wants, and nothing can end that.
#[test]
fn a_link_that_goes_does_not_wait_for_a_name_that_is_looked_up() {
    let link = Link::new(&Destination::Local("http://127.0.0.1:9/v1".parse().unwrap()));
    link.run(async {
        tokio::task::spawn_blocking(|| std::thread::sleep(Duration::from_secs(5)));
    })
    .unwrap();
    let began = Instant::now();
    drop(link);
    assert!(began.elapsed() < Duration::from_secs(2), "{:?}", began.elapsed());
}

fn lease(launch: &Invocation) -> Lease {
    let to = match cloud::route(launch) {
        Some((route, _)) => Destination::Cloud(route),
        None => Destination::Local("http://127.0.0.1:9/v1".parse().unwrap()),
    };
    Lease::new(launch, &to)
}

/// As a task that got its final answer.
fn finish(mut lease: Lease) -> Rc<Link> {
    lease.client().unwrap();
    lease.answered(true);
    lease.shared()
}

#[test]
fn only_a_task_of_the_bar_leaves_its_link_and_only_for_a_while() {
    let bar = launch(HOSTED.0, HOSTED.1, 9);
    let resumed = |launch: &Invocation| {
        let mut next = lease(launch);
        next.resume();
        next.shared()
    };
    // No request of the bar was taken.
    finish(lease(&bar));
    assert!(waits().is_none());

    begin(false);
    let link = finish(lease(&bar));
    assert!(waits().is_some_and(|left| left <= QUIET));
    begin(true);
    assert!(Rc::ptr_eq(&resumed(&bar), &link));
    assert!(waits().is_none(), "one request may have it");
    // Another model or address.
    for other in [
        launch("custom/other", HOSTED.1, 9),
        launch(HOSTED.0, HOSTED.1, 10),
        launch(LOCAL.0, LOCAL.1, 9),
    ] {
        begin(false);
        let link = finish(lease(&bar));
        begin(true);
        assert!(!Rc::ptr_eq(&resumed(&other), &link));
        assert!(waits().is_none());
    }
    // It waited too long.
    for look in [expire, || begin(true)] {
        begin(false);
        finish(lease(&bar));
        PLACE.with_borrow_mut(|place| match place {
            Place::Left(left) => left.until = Instant::now(),
            _ => panic!("a link waits"),
        });
        assert_eq!(waits(), Some(Duration::ZERO));
        look();
        assert!(waits().is_none());
    }
    // Private mode came while the task ran, or while the link waited.
    begin(false);
    let task = lease(&bar);
    close();
    finish(task);
    assert!(waits().is_none());
    begin(false);
    finish(lease(&bar));
    close();
    begin(true);
    assert!(waits().is_none());
    // A task that did not get to its answer, or that was bound to one app.
    begin(false);
    lease(&bar).client().unwrap();
    assert!(waits().is_none());
    let mut bound = lease(&bar);
    bound.keep_to_itself();
    finish(bound);
    assert!(waits().is_none());
    // Everything that is no conversation of the bar.
    for (model, args) in [
        ("custom/m", &["--cloud-handoff"][..]),
        ("custom/m", &["--cloud-bar", MULTI_EDITOR_BAR]),
        ("ollama/m", &[MULTI_EDITOR_BAR]),
        ("ollama/m", &["--private-visual", "Notes"]),
        ("ollama/m", &["--handoff-text"]),
    ] {
        begin(false);
        finish(lease(&launch(model, args, 9)));
        assert!(waits().is_none(), "{args:?}");
    }
}

fn image() -> Option<WindowImage> {
    Some(WindowImage::fixture("Notes", window([1280, 800])).unwrap())
}

#[test]
fn a_task_of_ten_steps_has_one_connection() {
    let go = AtomicBool::new(false);
    for (name, model, args) in [
        ("local", "ollama/offline-check", &["--local-visual"][..]),
        ("hosted", "custom/sees-all", &["--cloud-bar", hosted::PICTURES]),
    ] {
        let look = json!({"action":{"version":1,"kind":"read","app":"Notes"}});
        let click = json!({"action":{"version":1,"kind":"click","app":"Notes","x":40,"y":17}});
        let mut replies = vec![stay(look)];
        replies.extend((0..10).map(|_| stay(click.clone())));
        replies.push(stay(json!({"done":"Saved"})));
        let (port, server) = keep(replies);
        let mut planner = Planner::new(&launch(model, args, port), "Save the draft").unwrap();
        assert!(matches!(planner.next(None, None, &go), Ok(Turn::Action(_))));
        for _ in 0..10 {
            let step = planner.next(Some("Notes, 1280x800"), image(), &go);
            assert!(matches!(step, Ok(Turn::Action(_))), "{:?}", step.err());
            assert!(matches!(planner.verification("Clicked", &go), Ok(Turn::Action(_))));
        }
        assert!(matches!(
            planner.next(Some("Notes, 1280x800"), image(), &go),
            Ok(Turn::Done(_))
        ));
        drop(planner);
        let line = server.join().unwrap();
        count(&format!("ten steps, {name}"), &line);
        assert_eq!(line.used(), [0; 12]);
    }
}

#[test]
fn a_guide_with_sixteen_looks_has_one_connection() {
    let go = AtomicBool::new(false);
    for (name, model, args) in [
        ("local", "ollama/offline-check", &["--local-preview"][..]),
        (
            "hosted",
            "custom/sees-all",
            &["--cloud-bar", hosted::GUIDE, hosted::PICTURES],
        ),
    ] {
        let look = json!({"action":{"version":1,"kind":"read","app":"Notes"}});
        let step = json!({"app":"Notes","step":{"kind":"click","title":"Click File"}});
        let mut replies = vec![stay(look)];
        replies.extend((0..15).map(|_| stay(step.clone())));
        replies.push(stay(json!({"done":"Saved"})));
        let (port, server) = keep(replies);
        let mut planner = Planner::new(&launch(model, args, port), "Save the draft").unwrap();
        planner.enable_guide();
        let sees = planner.sees();
        assert!(matches!(planner.next(None, None, &go), Ok(Turn::Action(_))));
        for _ in 0..15 {
            let step = planner.next(Some("Notes, 1280x800"), image().filter(|_| sees), &go);
            assert!(matches!(step, Ok(Turn::GuideStep(_))), "{:?}", step.err());
            planner.step_followed().unwrap();
        }
        let done = planner.next(Some("Notes, 1280x800"), image().filter(|_| sees), &go);
        assert!(matches!(done, Ok(Turn::Done(_))));
        drop(planner);
        let line = server.join().unwrap();
        count(&format!("sixteen looks, {name}"), &line);
        assert_eq!(line.used(), [0; 17]);
    }
}
