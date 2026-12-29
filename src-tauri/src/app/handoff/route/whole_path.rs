//! **Visible pixels only** from the saved setting to the window: the selector,
//! the Agent, a real worker, a real driver process and a window of another
//! program, for the bar, for Handoff, for each kind of Drive step and for the
//! local tools. An adapter writes down every accessibility call of all these
//! processes and makes it fail (`accessibility/record.rs`). The tasks finish,
//! and there is none.
//!
//! Only on the virtual display of Wine, because the input is real. Wine has
//! no picture and no text recognition of a window, so a painted picture and
//! the lines that belong to it stand in for them. A model server on this PC
//! gives written answers.
use super::*;
use crate::{
    accessibility::{record::Recorder, Call},
    agent::Agent,
    desktop_driver::testbed::{wine, Alone, Program, AT},
    hands::{Hands, Host, Received},
    mcp_native::whole_client::Client,
    model_ref::ModelRef,
    native_agent::{
        fake_model::{says, serve, Sent, PORT},
        locator::eye::EYE,
        painted::{FORM, OPENED, SENT, SPINS},
        tally,
    },
    remote::{RemoteAction, RemoteHub, Reply},
};
use serde_json::json;
use std::{
    sync::{mpsc, Arc, Mutex},
    thread::{sleep, JoinHandle},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

mod counts;
mod local_tools;

const SEES: &str = "ollama/qwen3-vl:4b";
const READS: &str = "ollama/llama3.2";
/// The middle of "Open" and of "Send message" in the painted form.
const OPEN: [i32; 2] = [50, 70];
const SEND: [i32; 2] = [80, 110];

type Steps<T> = Result<T, String>;

/// The bar as `hands.rs` sees it. It lets go of everything it is asked for.
#[derive(Default)]
struct Bar {
    sent: Vec<String>,
    /// How often it stepped aside for an agreement, and whether it is now.
    aside: (usize, bool),
}

impl Host for Bar {
    fn hold_esc(&mut self) -> Steps<()> {
        Ok(())
    }
    fn release_esc(&mut self) -> Steps<()> {
        Ok(())
    }
    fn show(&mut self, _: &str) -> Steps<()> {
        Ok(())
    }
    fn click_through(&mut self, on: bool) -> Steps<()> {
        self.aside = (self.aside.0 + usize::from(on), on);
        Ok(())
    }
    fn step_through(&mut self, _: bool) -> Steps<()> {
        Ok(())
    }
    fn send(&mut self, line: &str) {
        self.sent.push(line.into());
    }
    fn log(&mut self, message: &str) {
        println!("{message}");
    }
    fn clock_ms(&mut self) -> u64 {
        0
    }
    fn put_back_at(&mut self, _: u64) {}
}

struct World {
    saved: Settings,
    agent: Agent,
    lines: mpsc::Receiver<String>,
    hands: Hands,
    bar: Bar,
    hub: RemoteHub,
    token: String,
    asks: mpsc::Receiver<(RemoteAction, Reply)>,
    /// Who waits for the answer to a step.
    steps: Vec<(String, Reply)>,
    /// What the calling agent got.
    heard: Vec<Value>,
    app: Program,
    /// None where the programs may be asked.
    calls: Option<Recorder>,
    tally: tally::Shared,
    /// What its driver had been asked when the first question of a task was on screen.
    unasked: Option<Vec<&'static str>>,
    _alone: Alone,
}

fn agent(saved: &Settings) -> (Agent, mpsc::Receiver<String>) {
    let (tx, lines) = mpsc::channel();
    let saved = Arc::new(Mutex::new(saved.clone()));
    let choose = move |command: &Value, pending: Option<&str>, pick: &dyn Fn(&Ask<'_>) -> Route| {
        let ask = Ask {
            dir: Path::new("absent-test-runtime"),
            saved: &saved.lock().unwrap(),
            command,
            pending,
            fake: false,
            voiced: false,
            // The switch of the local tools goes with the stand-in for their model.
            var: &|name| {
                let on = if EYE.get().is_some() { "1" } else { "0" };
                (name == "VAYUN_NATIVE_LOCATOR").then(|| on.into())
            },
        };
        super::choose(&ask, pick)
    };
    let (person, client, steps) = (choose.clone(), choose.clone(), choose);
    let sink = Arc::new(move |line| drop(tx.send(line)));
    let agent = Agent::new(sink)
        .with_overlay_route(move |command, pending| person(command, pending, &bar))
        .with_handoff_route(move |command| client(command, None, &handoff))
        .with_drive_route(move |call| steps(&Value::Null, None, &|ask| drive(ask, call)));
    (agent, lines)
}

fn start(text: &str) -> String {
    json!({"dir":"command","type":"start","task":"t","mode":"act","text":text,"ui":["confirm_picture"]}).to_string()
}

impl World {
    fn open(model: &str, pixels_only: bool) -> Option<Self> {
        wine().then(|| {
            let alone = Alone::wait();
            let saved = Settings {
                model: ModelRef::parse(model).unwrap(),
                mcp_enabled: true,
                pixels_only,
                local_decision_model: true,
                decision_vision: true,
                decision_provider: "ollama".into(),
                decision_model: "offline-check".into(),
                ..Settings::default()
            };
            let calls = Recorder::arm();
            let tally = tally::begin();
            let (tx, asks) = mpsc::channel();
            let tx = Mutex::new(tx);
            let token = crate::remote::new_token();
            let hub = RemoteHub::start(token.clone(), move |action, reply| {
                drop(tx.lock().unwrap().send((action, reply)));
            });
            let hub = hub.unwrap();
            hub.checks.lock().unwrap().configure(&saved);
            let (agent, lines) = agent(&saved);
            Self {
                agent,
                lines,
                hands: Hands::new(),
                bar: Bar::default(),
                hub,
                token,
                asks,
                steps: Vec::new(),
                heard: Vec::new(),
                app: Program::named("app"),
                calls: Some(calls),
                tally,
                unasked: None,
                saved,
                _alone: alone,
            }
        })
    }

    /// Other tests open and close windows on this display. The task then ends,
    /// as it should, and is started again from its beginning.
    fn again<T>(&mut self, mut flow: impl FnMut(&mut Self) -> Steps<T>) -> T {
        let end = Instant::now() + Duration::from_secs(60);
        loop {
            self.app.ask(&format!("picture {FORM}"));
            self.app.ask("front");
            sleep(Duration::from_millis(50));
            self.app.seen();
            self.steps.clear();
            self.heard.clear();
            self.unasked = None;
            (self.hands, self.bar) = Default::default();
            match flow(self) {
                Ok(done) => return done,
                Err(reason) => assert!(Instant::now() < end, "{reason}"),
            }
        }
    }

    /// A new worker with these answers of its model.
    fn model(&mut self, answers: &[Value]) -> JoinHandle<Vec<Sent>> {
        let answers = answers.iter().map(|answer| says("ollama", answer)).collect();
        let (port, server) = serve(answers);
        PORT.set(Some(port));
        self.worker();
        server
    }

    /// A new worker. The one before it ends with its driver.
    fn worker(&mut self) {
        (self.agent, self.lines) = agent(&self.saved);
    }

    /// A command of the page, which the app's side of the bar hears first.
    fn page(&mut self, line: &str) {
        self.hands.sent(line, &mut self.bar);
        self.agent.send(line);
    }

    /// The app's own answers for the bar. `false`: the page never sees the line.
    fn overlay(&mut self, line: &str) -> bool {
        let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
        let received = self.hands.received(line, now.as_millis() as u64, &mut self.bar);
        for line in std::mem::take(&mut self.bar.sent) {
            self.agent.send(&line);
        }
        received == Received::Forward
    }

    fn act(&self, kind: &str, more: Value) -> Value {
        let mut action = json!({"version":1,"kind":kind,"app":self.app.app});
        action
            .as_object_mut()
            .unwrap()
            .extend(more.as_object().unwrap().clone());
        json!({ "action": action })
    }

    /// The part of the app between a connection and the Agent.
    fn serve(&mut self) {
        while let Ok((action, reply)) = self.asks.try_recv() {
            match &action {
                RemoteAction::Begin { text, mode } => {
                    self.hub.started_by("t", Some(&reply));
                    reply.send(r#"{"type":"accepted","task":"t"}"#);
                    let start = json!({"dir":"command","type":"drive","task":"t","mode":mode,"text":text});
                    self.agent.send_remote(&start.to_string());
                }
                RemoteAction::Step { id, .. } => {
                    self.hub.checks.lock().unwrap().step(&action);
                    self.steps.push((id.clone(), reply));
                    self.agent.send_remote(&action.worker_line().unwrap());
                }
                RemoteAction::Vision(check) => {
                    // The model that decides gets the picture of the approved read, and says "the second".
                    let request = self.hub.take_vision(check, &reply).expect("the picture of this window");
                    assert!(request.image.starts_with("iVBOR"));
                    reply.send(&check.result(2));
                }
                _ => self.agent.send_remote(&action.worker_line().unwrap()),
            }
        }
    }

    /// The next event for the person. Everything for the calling agent goes to it meanwhile.
    fn event(&mut self, client: &mut Option<Client>) -> Steps<Option<Value>> {
        let end = Instant::now() + Duration::from_secs(20);
        while Instant::now() < end {
            self.serve();
            if let Some(client) = client {
                self.heard.extend(client.answers());
                if !self.heard.is_empty() {
                    return Ok(None);
                }
            }
            let Ok(line) = self.lines.recv_timeout(Duration::from_millis(5)) else {
                continue;
            };
            let event: Value = serde_json::from_str(&line).unwrap();
            if event["dir"] == "reply" {
                let id = event["id"].as_str().unwrap();
                let at = self.steps.iter().position(|(known, _)| known == id).unwrap();
                self.hub.checks.lock().unwrap().answered(id, &line);
                self.steps.remove(at).1.send(&line);
                continue;
            }
            self.hub.relay(&line);
            if !self.overlay(&line) {
                continue;
            }
            match event["type"].as_str().unwrap() {
                "failed" | "stopped" | "paused" => return Err(line),
                // The agent that drives hears the end from its own connection.
                "done" if client.is_some() => {}
                "confirm" | "done" => return Ok(Some(event)),
                _ => {}
            }
        }
        Err("no answer".into())
    }

    /// Says yes to each of these questions, in this order. The window looks
    /// like the number beside it from then on.
    fn agree(&mut self, client: &mut Option<Client>, questions: &[(&str, u32)]) -> Steps<Vec<String>> {
        let mut asked = Vec::new();
        for (part, picture) in questions {
            let event = self.event(client)?;
            if self.unasked.is_none() {
                self.unasked = Some(self.tally.lock().unwrap().lines.clone());
            }
            let Some(event) = event.filter(|event| event["type"] == "confirm") else {
                return Err(format!("no question {part:?}: {:?}", self.heard));
            };
            let question = event["question"].as_str().unwrap().to_owned();
            assert!(question.contains(part), "{part:?}: {question}");
            asked.push(question);
            self.app.ask(&format!("picture {picture}"));
            let yes = json!({"dir":"command","type":"answer","task":"t","id":event["id"],"allow":true});
            self.page(&yes.to_string());
        }
        Ok(asked)
    }

    /// One whole task of the bar or of Handoff.
    fn task(&mut self, remote: bool, questions: &[(&str, u32)]) -> Steps<Vec<String>> {
        let start = start("Open my notes");
        if remote {
            self.agent.send_remote(&start);
        } else {
            self.page(&start);
        }
        self.finished(questions).map(|(asked, _)| asked)
    }

    /// The questions until the task is done, and its last event.
    fn finished(&mut self, questions: &[(&str, u32)]) -> Steps<(Vec<String>, Value)> {
        let asked = self.agree(&mut None, questions)?;
        match self.event(&mut None)? {
            Some(event) if event["type"] == "done" => Ok((asked, event)),
            event => Err(format!("not done: {event:?}")),
        }
    }

    /// One call of the agent that drives, with the questions it leads to.
    fn call(
        &mut self,
        client: &mut Option<Client>,
        tool: &str,
        arguments: &Value,
        questions: &[(&str, u32)],
    ) -> Steps<(Value, Vec<String>)> {
        client.as_mut().unwrap().call(tool, arguments);
        let asked = self.agree(client, questions)?;
        match self.event(client)? {
            None => Ok((self.heard.remove(0), asked)),
            Some(event) => Err(format!("another question: {event}")),
        }
    }

    fn drives(&mut self) -> Steps<Option<Client>> {
        let mut settings = serde_json::to_value(&self.saved).unwrap();
        settings["decisionVision"] = json!(true);
        let mut client = Some(Client::connect(self.hub.port(), &self.token, &settings));
        let (begun, _) = self.call(&mut client, "begin", &json!({"goal":"Open my notes"}), &[])?;
        assert_eq!(begun["result"]["isError"], false, "{begun}");
        Ok(client)
    }

    /// Whether the window got one press and one release there since the last look.
    fn clicked(&mut self, [x, y]: [i32; 2]) -> bool {
        let expected = [format!("0x201 0x1 {x},{y} 10"), format!("0x202 0x0 {x},{y} 00")];
        let end = Instant::now() + Duration::from_secs(1);
        let mut lines = self.app.seen();
        while !expected.iter().all(|line| lines.contains(line)) && Instant::now() < end {
            sleep(Duration::from_millis(20));
            lines.extend(self.app.seen());
        }
        sleep(Duration::from_millis(20));
        lines.extend(self.app.seen());
        let times = |line| lines.iter().filter(|seen| *seen == line).count();
        expected.iter().all(|line| times(line) == 1)
    }

    fn calls(&self) -> Vec<Call> {
        self.calls.as_ref().unwrap().calls()
    }

    fn streams(&self) -> usize {
        self.calls.as_ref().unwrap().streams()
    }

    /// The adapter and the window agree: nobody asked for anything.
    fn nobody_asked(&mut self) {
        assert_eq!(self.calls(), []);
        // Not even a call that went around the door would be missed here.
        assert_eq!(self.app.ask("asked"), "0");
    }
}

impl Drop for World {
    fn drop(&mut self) {
        tally::join(None);
        // The next test may run on this thread.
        PORT.set(None);
        EYE.set(None);
    }
}

const FIELD: &str = "not in a password field";

#[test]
fn a_task_with_pictures_makes_no_accessibility_call_from_the_bar_or_a_handoff() {
    let Some(mut world) = World::open(SEES, true) else {
        return;
    };
    let [x, y] = OPEN;
    let answers = [
        json!({"action":{"version":1,"kind":"list_apps"}}),
        world.act("read", json!({})),
        world.act("click", json!({"x":x,"y":y})),
        world.act("type", json!({"text":"hi"})),
        json!({"done":"Your notes are open."}),
    ];
    for remote in [false, true] {
        let sent = world.again(|world| {
            let server = world.model(&answers);
            let asked = world.task(
                remote,
                &[
                    ("plan", FORM),
                    ("names", FORM),
                    ("Capture", FORM),
                    ("click(at=(50, 70))", FORM),
                    ("Capture", OPENED),
                    ("type_text(\"hi\")", OPENED),
                    ("Capture", SPINS),
                ],
            )?;
            assert!(asked[5].contains(FIELD), "{}", asked[5]);
            assert!(world.clicked(OPEN));
            Ok(server.join().unwrap())
        });
        let pictures = sent
            .iter()
            .filter(|sent| sent.body.to_string().contains("data:image/png;base64,iVBOR"));
        assert_eq!((sent.len(), pictures.count()), (5, 3));
        world.nobody_asked();
    }
}

/// The steps of a plan are checked with recognized text and pixels alone.
#[test]
fn a_local_plan_of_the_bar_makes_no_accessibility_call() {
    let Some(mut world) = World::open(SEES, true) else {
        return;
    };
    let step = |label: &str, text: &str| {
        json!({"kind":"click","title":"Go on","label":label,
        "expect":{"kind":"tree_text","text":text}})
    };
    let plan = json!({"run_plan":{"app":world.app.app,
        "steps":[step("Open", "Notes opened"), step("Send message", "Message sent")]}});
    let answers = [
        world.act("read", json!({})),
        plan,
        json!({"done":"The message is sent."}),
    ];
    world.again(|world| {
        let server = world.model(&answers);
        world.task(
            false,
            &[
                ("plan", FORM),
                ("Capture", FORM),
                ("check the proposed plan targets", FORM),
                (".click()", FORM),
                ("verify the last input", OPENED),
                (".click()", OPENED),
                ("verify the last input", SENT),
                ("Capture", SENT),
            ],
        )?;
        assert_eq!(server.join().unwrap().len(), 3);
        Ok(())
    });
    world.nobody_asked();
}

#[test]
fn a_model_without_pictures_gets_recognized_text_and_no_app_is_asked() {
    let Some(mut world) = World::open(READS, true) else {
        return;
    };
    let read = world.act("read", json!({}));
    let answers = [
        read,
        world.act("click", json!({"element":2})),
        json!({"done":"Your notes are open."}),
    ];
    for remote in [false, true] {
        let sent = world.again(|world| {
            let server = world.model(&answers);
            let asked = world.task(
                remote,
                &[
                    ("plan", FORM),
                    ("Read the foreground window", FORM),
                    ("element(2).click()", FORM),
                    ("Read the foreground window", OPENED),
                ],
            )?;
            for at in [0, 1, 3] {
                assert!(
                    asked[at].contains("only the text recognized in its picture"),
                    "{}",
                    asked[at]
                );
            }
            assert!(world.clicked(OPEN));
            Ok(server.join().unwrap())
        });
        let read = sent[1].body.to_string();
        assert!(read.contains("Send message"), "{read}");
        assert!(!read.contains("data:image"));
        assert!(sent[2].body.to_string().contains("Notes opened"));
        world.nobody_asked();
    }
}

/// Without the name of an app: the picture of the screen, and the window that Windows has under each point.
#[test]
fn the_whole_screen_makes_no_accessibility_call_for_a_model_or_an_agent_that_drives() {
    const SCREEN: &str = "*whole screen*";
    let Some(mut world) = World::open(SEES, true) else {
        return;
    };
    // Where the picture that the model gets has it. It is made smaller for a wide display.
    let displays = crate::desktop_driver::displays();
    let [(_, [0, 0, width, height])] = displays[..] else {
        panic!("one display was expected: {displays:?}");
    };
    let (long, small) = (width.max(height), width.max(height).min(1280));
    let [x, y] = [0, 1].map(|axis| ((AT[axis] + OPEN[axis]) * small + long - 1) / long);
    let there = [x * long / small - AT[0], y * long / small - AT[1]];
    let answers = [
        json!({"action":{"version":1,"kind":"read","app":SCREEN}}),
        json!({"action":{"version":1,"kind":"click","app":SCREEN,"x":x,"y":y}}),
        json!({"done":"Your notes are open."}),
    ];
    world.again(|world| {
        let server = world.model(&answers);
        let questions = [
            ("plan", FORM),
            ("everything visible", FORM),
            ("goes to", FORM),
            ("everything visible", OPENED),
        ];
        world.task(false, &questions)?;
        assert!(world.clicked(there));
        assert_eq!(server.join().unwrap().len(), 3);
        Ok(())
    });
    world.nobody_asked();
    let look = json!({"title":"Look","action":{"version":1,"kind":"read"}});
    world.again(|world| {
        let mut client = world.drives()?;
        let client = &mut client;
        world.call(client, "act", &look, &[("everything visible", FORM)])?;
        // An agent that drives names a point of the desktop.
        let [x, y] = [AT[0] + OPEN[0], AT[1] + OPEN[1]];
        let click = json!({"title":"Go on","code":format!("computer.click(at=({x}, {y}))")});
        world.call(client, "act", &click, &[("goes to", FORM)])?;
        assert!(world.clicked(OPEN));
        world.call(client, "act", &look, &[("everything visible", OPENED)])?;
        let typing = json!({"title":"Go on","code":"computer.type_text(\"hi\")"});
        let (_, asked) = world.call(client, "act", &typing, &[("goes to", OPENED)])?;
        assert!(asked[0].contains(FIELD), "{}", asked[0]);
        Ok(())
    });
    world.nobody_asked();
}

/// Reads and single steps of an agent on this PC.
#[test]
fn an_agent_that_drives_makes_no_accessibility_call() {
    let Some(mut world) = World::open(SEES, true) else {
        return;
    };
    let app = world.app.app.clone();
    let code = |code: &str| json!({"title":"Go on","code":format!("computer.app({}).{code}", json!(app))});
    world.again(|world| {
        let mut client = world.drives()?;
        let client = &mut client;
        let (names, _) = world.call(
            client,
            "act",
            &json!({"title":"Look","action":{"version":1,"kind":"list_apps"}}),
            &[("names", FORM)],
        )?;
        assert!(names.to_string().contains(&app));
        let (read, _) = world.call(client, "observe", &json!({"app":app}), &[("text", FORM)])?;
        let read = read.to_string();
        assert!(
            read.contains("Send message") && read.contains("so no app is asked for its controls"),
            "{read}"
        );
        world.call(client, "act", &code("click(at=(50, 70))"), &[("click", FORM)])?;
        assert!(world.clicked(OPEN));
        // An input needs a picture that is newer than the last one.
        let typing = code("type_text(\"hi\")");
        let (stale, _) = world.call(client, "act", &typing, &[])?;
        assert!(stale.to_string().contains("not_run"), "{stale}");
        world.call(client, "observe", &json!({"app":app}), &[("text", OPENED)])?;
        let (_, asked) = world.call(client, "act", &typing, &[("type", OPENED)])?;
        assert!(asked[0].contains(FIELD), "{}", asked[0]);
        let (after, _) = world.call(client, "observe", &json!({"app":app}), &[("text", OPENED)])?;
        assert!(after.to_string().contains("Notes opened"));
        world.call(client, "finish", &json!({"summary":"Done"}), &[])?;
        Ok(())
    });
    world.nobody_asked();
}

#[test]
fn a_plan_and_a_visual_choice_of_that_agent_make_no_accessibility_call() {
    let Some(mut world) = World::open(SEES, true) else {
        return;
    };
    let app = world.app.app.clone();
    let click = |element: u64, label: &str, text: &str| {
        json!({"kind":"click","title":"Go on","element":element,"label":label,
        "expect":{"kind":"tree_text","text":text}})
    };
    let (open, send) = (
        click(2, "Open", "Notes opened"),
        click(3, "Send message", "Message sent"),
    );
    world.again(|world| {
        let mut client = world.drives()?;
        let client = &mut client;
        world.call(client, "observe", &json!({"app":app}), &[("text", FORM)])?;
        let plan = json!({"app":app,"request_id":"one","steps":[open]});
        // First only the picture changes, as with a spinner, and the text comes later. That is no proof yet.
        let questions = [("text", FORM), ("click", FORM), ("text", SPINS), ("text", OPENED)];
        let (done, _) = world.call(client, "run_plan", &plan, &questions)?;
        assert_eq!(done["result"]["structuredContent"]["complete"], true, "{done}");
        assert!(world.clicked(OPEN));
        let choice = json!({"app":app,"request_id":"two","steps":[{"kind":"choose","goal":"Go on",
            "options":[{"when":"A list is shown","action":open},{"when":"The form is ready","action":send}]}]});
        world.app.ask(&format!("picture {FORM}"));
        let questions = [
            ("text", FORM),
            ("image", FORM),
            ("image", FORM),
            ("text", FORM),
            ("click", FORM),
            ("text", SENT),
        ];
        let (done, _) = world.call(client, "run_plan", &choice, &questions)?;
        assert_eq!(done["result"]["structuredContent"]["complete"], true, "{done}");
        assert!(world.clicked(SEND));
        Ok(())
    });
    world.nobody_asked();
}

/// The person needs a moment to say yes. What they said yes to is the window as it was.
#[test]
fn a_window_that_changes_while_the_question_is_open_gets_no_input() {
    let Some(mut world) = World::open(SEES, true) else {
        return;
    };
    let app = world.app.app.clone();
    let title = world.app.title.clone();
    let click = json!({"title":"Go on","code":format!("computer.app({}).click(at=(50, 70))", json!(app))});
    let spins = format!("picture {SPINS}");
    let changes = [
        (spins.as_str(), "picture 101".to_owned()),
        ("title Another", format!("title {title}")),
        ("move 210,160", "move 200,160".into()),
        ("cover", String::new()),
    ];
    for (change, back) in changes {
        world.again(|world| {
            let mut client = world.drives()?;
            let client = &mut client;
            world.call(client, "observe", &json!({"app":app}), &[("text", FORM)])?;
            client.as_mut().unwrap().call("act", &click);
            let Some(question) = world.event(client)? else {
                return Err(format!("no question: {:?}", world.heard));
            };
            let over = (change == "cover").then(|| Program::named("cover"));
            if over.is_none() {
                world.app.ask(change);
            }
            let yes = json!({"dir":"command","type":"answer","task":"t","id":question["id"],"allow":true});
            world.agent.send(&yes.to_string());
            let end = world.event(client);
            drop(over);
            world.app.ask(&back);
            assert!(!world.clicked(OPEN), "{change}");
            match end? {
                None => assert!(
                    !world.heard.remove(0).to_string().contains("\\\"outcome\\\":\\\"ran"),
                    "{change}"
                ),
                // It may ask to bring the window forward. That is no click.
                Some(event) => assert!(!event["question"].to_string().contains("click("), "{change}: {event}"),
            }
            Ok(())
        });
    }
    world.nobody_asked();
}

/// The adapter would have seen a call: without the setting the same steps make them.
#[test]
fn with_the_setting_off_the_same_steps_ask_the_app() {
    let Some(mut world) = World::open(SEES, false) else {
        return;
    };
    let app = world.app.app.clone();
    let code = |code: &str| json!({"title":"Go on","code":format!("computer.app({}).{code}", json!(app))});
    let (typed, read) = world.again(|world| {
        world.calls();
        let mut client = world.drives()?;
        let client = &mut client;
        world.call(client, "act", &code("read(view=\"image\")"), &[("image", FORM)])?;
        let (_, asked) = world.call(client, "act", &code("type_text(\"hi\")"), &[("type", FORM)])?;
        assert!(!asked[0].contains(FIELD), "{}", asked[0]);
        let typed = world.calls();
        world.call(client, "observe", &json!({"app":app}), &[("controls", FORM)])?;
        Ok((typed, world.calls()))
    });
    assert_eq!((typed, read), (vec![Call::Focus], vec![Call::Tree]));
}
