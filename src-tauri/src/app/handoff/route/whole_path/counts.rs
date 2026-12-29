//! What one whole task costs: how many drivers it starts, what it asks them,
//! and how often its worker wakes only to look around while it waits.
use super::*;
use crate::native_agent::tally::{self, Shared, Tally};
use crate::settings::OverlayMode;

fn open(change: impl FnOnce(&mut Settings, &str)) -> Option<(World, Shared)> {
    let mut world = World::open(SEES, false)?;
    let app = world.app.app.clone();
    change(&mut world.saved, &app);
    world.calls = None;
    let tally = world.tally.clone();
    Some((world, tally))
}

/// Read the bytes and the turns of a wait with `--nocapture`. They change a little from run to run.
fn say(name: &str, tally: &Tally) {
    println!("{name}: {tally:?}");
}

/// Drivers, lists of the running apps, windows looked up, pictures, how many of those were packed, lists of controls
/// and inputs.
fn costs(name: &str, world: &World, tally: &Tally, expected: [usize; 7]) {
    say(name, tally);
    // The one driver is on its way before the first yes. It is asked for nothing until then.
    assert!(tally.lines[0].starts_with("start ") && tally.lines[1] == "hello");
    let early = world.unasked.as_ref().unwrap();
    assert!(early.len() <= 2 && tally.lines.starts_with(early), "{name}: {early:?}");
    assert!(tally.all_ended(), "{name}: a driver outlives its task");
    let counts = ["title", "capture", "elements", "execute"].map(|line| tally.count(line));
    let [looked, pictures, controls, inputs] = counts;
    let lists = tally.count("names") + tally.count("list");
    let spent = [tally.starts(), lists, looked, pictures, tally.packed, controls, inputs];
    assert_eq!(spent, expected, "{name}: {:?}", tally.lines);
    assert_eq!(tally.count("hello"), tally.starts());
    // One operation for each of the rest, except that the lines of a look-up belong together.
    assert_eq!(tally.count("begin"), tally.count("finish"));
}

#[test]
fn an_act_task_with_two_inputs() {
    let Some((mut world, tally)) = open(|_, _| {}) else {
        return;
    };
    let [x, y] = OPEN;
    let answers = [
        world.act("read", json!({})),
        world.act("click", json!({"x":x,"y":y})),
        world.act("type", json!({"text":"hi"})),
        json!({"done":"Your notes are open."}),
    ];
    let tally = world.again(|world| {
        let server = world.model(&answers);
        world.app.ask("elements 1");
        tally::take(&tally);
        world.task(
            false,
            &[
                ("plan", FORM),
                ("Capture", FORM),
                ("click(at=(50, 70))", FORM),
                ("Capture", OPENED),
                ("type_text(\"hi\")", OPENED),
                ("Capture", SPINS),
            ],
        )?;
        server.join().unwrap();
        Ok(tally::take(&tally))
    });
    costs("act", &world, &tally, [1, 1, 5, 5, 3, 3, 2]);
}

#[test]
fn a_guide() {
    let Some((mut world, tally)) = open(|_, _| {}) else {
        return;
    };
    let app = world.app.app.clone();
    let answers = [
        world.act("read", json!({})),
        json!({"app":app,"step":{"kind":"click","title":"Open it","target":"Open"}}),
    ];
    let tally = world.again(|world| {
        let server = world.model(&answers);
        world.app.ask("elements 1");
        tally::take(&tally);
        let mut line: Value = serde_json::from_str(&start("Open my notes")).unwrap();
        line["mode"] = json!("guide");
        world.page(&line.to_string());
        world.agree(&mut None, &[("guide", FORM), ("Read", FORM)])?;
        server.join().unwrap();
        let end = Instant::now() + Duration::from_secs(20);
        loop {
            let line = world
                .lines
                .recv_timeout(Duration::from_secs(5))
                .map_err(|_| "no step")?;
            let event: Value = serde_json::from_str(&line).unwrap();
            if event["type"] == "guide" {
                break;
            }
            if ["failed", "stopped"].contains(&event["type"].as_str().unwrap()) || Instant::now() > end {
                return Err(line);
            }
        }
        world.page(r#"{"dir":"command","type":"stop","task":"t"}"#);
        sleep(Duration::from_millis(200));
        Ok(tally::take(&tally))
    });
    costs("guide", &world, &tally, [1, 1, 1, 1, 1, 1, 0]);
}

#[test]
fn a_drive_session() {
    let Some((mut world, tally)) = open(|_, _| {}) else {
        return;
    };
    let app = world.app.app.clone();
    let code = |code: &str| json!({"title":"Go on","code":format!("computer.app({}).{code}", json!(app))});
    let tally = world.again(|world| {
        tally::take(&tally);
        let mut client = world.drives()?;
        let client = &mut client;
        let list = json!({"title":"Look","action":{"version":1,"kind":"list_apps"}});
        world.call(client, "act", &list, &[("names", FORM)])?;
        world.call(client, "act", &code("read(view=\"image\")"), &[("image", FORM)])?;
        world.call(client, "act", &code("click(at=(50, 70))"), &[("click", FORM)])?;
        world.call(client, "act", &code("read(view=\"image\")"), &[("image", OPENED)])?;
        world.call(client, "act", &code("type_text(\"hi\")"), &[("type", OPENED)])?;
        world.call(client, "act", &code("read(view=\"image\")"), &[("image", OPENED)])?;
        world.call(client, "finish", &json!({"summary":"Done"}), &[])?;
        // Its driver waits for the next task of the agent, and goes with the worker.
        world.worker();
        Ok(tally::take(&tally))
    });
    costs("drive", &world, &tally, [1, 1, 5, 5, 3, 0, 2]);
}

/// The agent begins the next task as soon as one is over, so nobody reads a question while a driver starts.
#[test]
fn drive_sessions_in_a_row_share_one_driver() {
    let Some((mut world, tally)) = open(|_, _| {}) else {
        return;
    };
    let app = world.app.app.clone();
    let read = json!({"title":"Look","code":format!("computer.app({}).read(view=\"image\")", json!(app))});
    let (looks, tally) = world.again(|world| {
        world.worker();
        tally::take(&tally);
        let mut looks = Vec::new();
        for _ in 0..4 {
            let mut client = world.drives()?;
            let began = Instant::now();
            world.call(&mut client, "act", &read, &[("image", FORM)])?;
            looks.push(began.elapsed().as_millis());
            world.call(&mut client, "finish", &json!({"summary":"Done"}), &[])?;
        }
        // It waits for a fifth one, and goes with its worker.
        world.worker();
        Ok((looks, tally::take(&tally)))
    });
    println!("looks, ms: {looks:?}");
    costs("drive in a row", &world, &tally, [1, 0, 4, 4, 4, 0, 0]);
}

#[test]
fn a_background_task() {
    let Some((mut world, tally)) = open(|saved, _| {
        saved.mode = OverlayMode::Background;
        saved.background_input = true;
        saved.pixels_only = false;
    }) else {
        return;
    };
    let [x, y] = OPEN;
    let answers = [
        world.act("read", json!({"view":"image"})),
        world.act("click", json!({"x":x,"y":y})),
        world.act("click", json!({"x":80,"y":110})),
        json!({"done":"Your notes are open."}),
    ];
    let tally = world.again(|world| {
        let mut cover = Program::start("front");
        cover.ask("front");
        let server = world.model(&answers);
        world.app.ask("elements 1");
        tally::take(&tally);
        let mut line: Value = serde_json::from_str(&start("Open my notes")).unwrap();
        line["background"] = json!(true);
        world.page(&line.to_string());
        world.finished(&[
            ("work in one background", FORM),
            ("background window", FORM),
            ("click", FORM),
            ("background window", OPENED),
            ("click", OPENED),
            ("background window", SENT),
        ])?;
        server.join().unwrap();
        Ok(tally::take(&tally))
    });
    costs("background", &world, &tally, [1, 1, 14, 7, 3, 3, 2]);
}

#[test]
fn a_private_task() {
    let Some((mut world, tally)) = open(|saved, app| {
        saved.private_mode = true;
        saved.private_app = Some(app.into());
    }) else {
        return;
    };
    let [x, y] = OPEN;
    let answers = [
        world.act("read", json!({})),
        world.act("click", json!({"x":x,"y":y})),
        world.act("type", json!({"text":"hi"})),
        json!({"done":"Your notes are open."}),
    ];
    let tally = world.again(|world| {
        let server = world.model(&answers);
        world.app.ask("elements 1");
        tally::take(&tally);
        world.task(
            false,
            &[
                ("work only in", FORM),
                ("Capture", FORM),
                ("click(at=(50, 70))", FORM),
                ("Capture", OPENED),
                ("type_text(\"hi\")", OPENED),
                ("Capture", SPINS),
            ],
        )?;
        server.join().unwrap();
        Ok(tally::take(&tally))
    });
    costs("private", &world, &tally, [1, 0, 5, 5, 3, 3, 2]);
}

#[test]
fn a_driver_that_nobody_used_ends_with_a_no_and_with_a_stop() {
    let Some((mut world, tally)) = open(|_, _| {}) else {
        return;
    };
    for line in [r#""type":"answer","allow":false"#, r#""type":"stop""#] {
        let tally = world.again(|world| {
            tally::take(&tally);
            world.page(&start("Open my notes"));
            let question = world.event(&mut None)?.unwrap();
            let end = Instant::now() + Duration::from_secs(10);
            while tally.lock().unwrap().got == 0 {
                assert!(Instant::now() < end, "nobody made a driver ready");
                sleep(Duration::from_millis(10));
            }
            // It waits with the person, however long they read.
            sleep(Duration::from_millis(300));
            assert_eq!(tally.lock().unwrap().lines, ["start foreground", "hello"]);
            let id = &question["id"];
            world.page(&format!(r#"{{"dir":"command","task":"t","id":{id},{line}}}"#));
            assert!(world.event(&mut None).is_err(), "the task is over");
            Ok(tally::take(&tally))
        });
        assert!(tally.all_ended() && tally.lines.len() == 2, "{line}: {:?}", tally.lines);
    }
}

/// A search has a driver of its own, so the one of the task steps aside. The next one of the task is up before the
/// person said yes to the picture that it takes.
#[test]
fn the_look_after_a_local_tool_waits_for_no_driver() {
    let Some((mut world, tally)) = open(|_, _| {}) else {
        return;
    };
    EYE.set(Some(local_tools::eye));
    let answers = [
        world.act("read", json!({})),
        json!({"locate":{"app":world.app.app,"description":"Open"}}),
        json!({"done":"It is there."}),
    ];
    let (before, tally) = world.again(|world| {
        let server = world.model(&answers);
        world.app.ask("elements 1");
        tally::take(&tally);
        world.page(&start("Open my notes"));
        let until_the_answer = [
            ("plan", FORM),
            ("Capture", FORM),
            ("GUI-Actor", FORM),
            ("Capture the foreground window", FORM),
            ("Send this answer", FORM),
        ];
        world.agree(&mut None, &until_the_answer)?;
        let question = world.event(&mut None)?.ok_or("no question")?;
        let end = Instant::now() + Duration::from_secs(10);
        while tally.lock().unwrap().lines.last() != Some(&"hello") {
            assert!(Instant::now() < end, "nobody made a driver ready");
            sleep(Duration::from_millis(10));
        }
        let before = tally.lock().unwrap().lines.clone();
        world.page(&json!({"dir":"command","type":"answer","task":"t","id":question["id"],"allow":true}).to_string());
        world.finished(&[])?;
        server.join().unwrap();
        Ok((before, tally::take(&tally)))
    });
    say("search", &tally);
    assert!(before.ends_with(&["finish", "start foreground", "hello"]), "{before:?}");
    assert_eq!(tally.starts(), 3, "{:?}", tally.lines);
    assert!(tally.lines.starts_with(&before) && tally.all_ended());
}

/// Short, because the other tests wait for the display meanwhile.
const LOOK: Duration = Duration::from_secs(1);

#[test]
fn an_open_question_and_a_pause() {
    let Some((mut world, tally)) = open(|_, _| {}) else {
        return;
    };
    let app = world.app.app.clone();
    let code = |code: &str| json!({"title":"Go on","code":format!("computer.app({}).{code}", json!(app))});
    let (asked, paused, thinking) = world.again(|world| {
        tally::take(&tally);
        let mut client = world.drives()?;
        let client = &mut client;
        world.call(client, "act", &code("read(view=\"image\")"), &[("image", FORM)])?;
        tally::take(&tally);
        // Nothing to do for the task: the other agent thinks.
        sleep(LOOK);
        let thinking = tally::take(&tally);
        client.as_mut().unwrap().call("act", &code("click(at=(50, 70))"));
        world.event(client)?.ok_or("no question")?;
        tally::take(&tally);
        sleep(LOOK);
        let asked = tally::take(&tally);
        world.page(r#"{"dir":"command","type":"pause","task":"t"}"#);
        sleep(Duration::from_millis(100));
        tally::take(&tally);
        sleep(LOOK);
        Ok((asked, tally::take(&tally), thinking))
    });
    let wakes = |name, tally: &Tally| {
        say(name, tally);
        assert!(tally.lines.is_empty());
        tally.idle.get("mailbox").copied().unwrap_or(0)
    };
    assert_eq!(wakes("open question", &asked), 0);
    assert_eq!(wakes("pause", &paused), 0);
    // Four looks a second at the person's own input. They stay: a touch pauses the task.
    assert!((1..=5).contains(&wakes("the other agent thinks", &thinking)));
}
