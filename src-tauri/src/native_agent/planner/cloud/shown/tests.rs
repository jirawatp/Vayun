//! A server on this PC stands in for every provider. No real address, key or window.
use super::*;
use crate::native_agent::planner::Place;
use crate::{
    model_ref::ModelRef,
    native_agent::{
        desktop::WindowImage,
        fake_model::{accept, busy, head, listen, says, serve, window},
        planner::{
            batch, failure, guide,
            pictures::{takes, Sight},
            visual, Destination, Planner, Request, MAX_TURNS, NEEDS_PICTURES, READ_FIRST, RULES,
        },
    },
};
use base64::{engine::general_purpose::STANDARD, Engine};
use std::{
    io::Read,
    sync::{atomic::Ordering, Arc},
    thread::spawn,
    time::{Duration, Instant},
};

const KEY: &str = "synthetic-phrase";
const PROVIDERS: [&str; 6] = ["openai", "openrouter", "google", "deepseek", "custom", "anthropic"];
const BLIND: &str = r#"{"error":{"message":"private text: this model does not support image input"}}"#;
const URL_BUDGET: usize = 768 * 1024;

fn launch(provider: &str, model: &str, guide: bool) -> Invocation {
    let mut env: Vec<_> = ModelRef::parse(&format!("{provider}/{model}")).unwrap().env().into();
    if provider == "custom" {
        env.push((providers::ADDRESS_VARIABLE.into(), "http://127.0.0.1:9/v1".into()));
    }
    let mut args = vec!["--native-agent".into(), "--cloud-bar".into()];
    args.extend(guide.then(|| hosted::GUIDE.to_owned()));
    args.push(hosted::PICTURES.into());
    Invocation {
        program: Default::default(),
        cwd: Default::default(),
        args,
        env,
    }
}

fn read() -> Value {
    json!({"action":{"version":1,"kind":"read","app":"Notes"}})
}

/// The production route with the address of the server on this PC.
fn here(route: &Route, port: u16) -> Route {
    Route {
        provider: route.provider,
        reach: Reach::ThisPc,
        url: Url::parse(&format!("http://127.0.0.1:{port}/v1")).unwrap(),
    }
}

/// The model asks for a read. Nothing but text goes out before the person approved one.
fn asked(launch: &Invocation) -> Planner {
    let mut planner = Planner::new(launch, "Save the note").unwrap();
    if launch.args.iter().any(|flag| flag == hosted::GUIDE) {
        planner.enable_guide();
    } else {
        planner.enable_bar_plans();
    }
    let answer = planner.next_with(None, None, &AtomicBool::new(false), async |_, _, request, _| {
        let (body, _) = request.text()?;
        let wire = body.to_string();
        assert!(!wire.contains("image_url") && !wire.contains("base64"));
        Ok(Turn::Action(read()["action"].clone()))
    });
    assert!(matches!(answer, Ok(Turn::Action(_))));
    planner
}

fn see(planner: &mut Planner, port: u16, image: &str, stop: &AtomicBool) -> Result<Turn, &'static str> {
    let image = WindowImage::fixture("Notes", image.to_owned()).unwrap();
    planner.next_with(
        Some("Notes, short caption"),
        Some(image),
        stop,
        async |client, target, request, stop| {
            let Destination::Cloud(route) = target else {
                panic!("expected a hosted model")
            };
            let route = here(route, port);
            match request {
                Request::Picture(shown) => route.show_with(client, *shown, stop, Some(KEY.into())).await,
                request => {
                    let (body, expect) = request.text()?;
                    route.send(client, body, &expect, stop, Some(KEY.into())).await
                }
            }
        },
    )
}

/// The one picture of a request, and the rest of it without the picture.
fn picture(provider: &str, body: &Value) -> (&'static str, String, usize, Value) {
    let mut rest = body.clone();
    let user = rest["messages"].as_array_mut().unwrap().last_mut().unwrap();
    assert_eq!(user["role"], "user");
    let [text, image] = user["content"].as_array_mut().unwrap().as_mut_slice() else {
        panic!("expected one text and one picture")
    };
    assert_eq!(text["type"], "text");
    let slot = if provider == "anthropic" {
        assert_eq!(image["type"], "image");
        assert_eq!(image["source"]["type"], "base64");
        let kind = image["source"]["media_type"].as_str().unwrap().to_owned();
        let data = image["source"]["data"].take();
        format!("data:{kind};base64,{}", data.as_str().unwrap())
    } else {
        assert_eq!(image["type"], "image_url");
        image["image_url"]["url"].take().as_str().unwrap().to_owned()
    };
    let (media, data) = ["image/png", "image/jpeg"]
        .into_iter()
        .find_map(|media| Some((media, slot.strip_prefix(&format!("data:{media};base64,"))?)))
        .unwrap();
    (media, data.to_owned(), slot.len(), rest)
}

/// Width and height in the frame header of a JPEG.
fn jpeg_size(data: &str) -> [u32; 2] {
    let file = STANDARD.decode(data).unwrap();
    assert_eq!(file[..2], [0xff, 0xd8]);
    let mut at = 2;
    loop {
        let (kind, size) = (file[at + 1], usize::from(file[at + 2]) << 8 | usize::from(file[at + 3]));
        if (0xc0..=0xc3).contains(&kind) {
            let side = |at: usize| u32::from(file[at]) << 8 | u32::from(file[at + 1]);
            return [side(at + 7), side(at + 5)];
        }
        at += 2 + size;
    }
}

#[test]
fn every_provider_gets_the_approved_window_in_its_own_form_and_its_points_come_back_unchanged() {
    let image = window([900, 600]);
    for provider in PROVIDERS {
        let click = json!({"action":{"version":1,"kind":"click","app":"Notes","x":899,"y":17}});
        let (port, server) = serve(vec![says(provider, &click), says(provider, &json!({"done":"Saved"}))]);
        let mut planner = asked(&launch(provider, "sees-all", false));
        let go = AtomicBool::new(false);
        let Ok(Turn::Action(action)) = see(&mut planner, port, &image, &go) else {
            panic!("expected a click from {provider}")
        };
        assert_eq!(action, click["action"]);
        // The input is checked with a new read, which the session asks for like any other.
        let next = planner.verification("Clicked", &go);
        assert!(matches!(next, Ok(Turn::Action(read)) if read["kind"] == "read" && read["view"] == "image"));
        let second = window([640, 480]);
        assert!(matches!(see(&mut planner, port, &second, &go), Ok(Turn::Done(done)) if done == "Saved"));

        let sent = server.join().unwrap();
        assert_eq!(sent.len(), 2, "{provider}");
        for (sent, image) in sent.iter().zip([&image, &second]) {
            // `picture` accepts one only, so the first window is not in the second request.
            let (media, data, _, rest) = picture(provider, &sent.body);
            assert_eq!((media, &data), ("image/png", image), "{provider}");
            assert_eq!(rest["model"], "sees-all");
            assert_eq!(rest["stream"], false);
            let user = rest["messages"].as_array().unwrap().last().unwrap()["content"][0]["text"].clone();
            let input: Value = serde_json::from_str(user.as_str().unwrap()).unwrap();
            assert_eq!(input["goal"], "Save the note");
            let rules = rest.get("system").unwrap_or(&rest["messages"][0]["content"]);
            let rules = rules.as_str().unwrap();
            assert!(rules.starts_with(visual::RULES) && !rules.contains(RULES));
            assert!(rules.contains("run_plan"));
            // The key is in one header and nowhere else.
            assert!(!sent.body.to_string().contains(KEY));
            assert_eq!(sent.head.matches(KEY).count(), 1);
            let header = if provider == "anthropic" {
                "x-api-key: "
            } else {
                "authorization: Bearer "
            };
            assert!(sent.head.contains(&format!("{header}{KEY}")), "{provider}");
        }
        let kept = serde_json::to_string(&planner.conversation.history).unwrap();
        assert!(kept.len() < 1024 && !kept.contains("base64") && !kept.contains("iVBOR"));
    }
}

#[test]
fn a_large_window_goes_as_one_jpeg_with_as_many_pixels() {
    let size = [1280, 800];
    let image = busy(size);
    assert!(image.len() > URL_BUDGET);
    for provider in ["openai", "anthropic"] {
        let point = json!({"action":{"version":1,"kind":"scroll","app":"Notes","x":1279,"y":799,"direction":"down"}});
        let (port, server) = serve(vec![says(provider, &point)]);
        let mut planner = asked(&launch(provider, "sees-all", false));
        let answer = see(&mut planner, port, &image, &AtomicBool::new(false));
        assert!(matches!(answer, Ok(Turn::Action(action)) if action == point["action"]));
        let sent = server.join().unwrap();
        let (media, data, chars, _) = picture(provider, &sent[0].body);
        assert_eq!((media, jpeg_size(&data)), ("image/jpeg", size));
        assert!(chars <= URL_BUDGET && sent[0].body.to_string().len() < 1024 * 1024);
    }
    // A point outside of that window is no answer.
    let point = json!({"action":{"version":1,"kind":"scroll","app":"Notes","x":1280,"y":1,"direction":"down"}});
    let (port, server) = serve(vec![says("openai", &point)]);
    let mut planner = asked(&launch("openai", "sees-all", false));
    assert!(see(&mut planner, port, &image, &AtomicBool::new(false)).is_err());
    assert_eq!(server.join().unwrap().len(), 1);
}

#[test]
fn a_server_that_would_scale_the_picture_gets_it_scaled_and_its_points_come_back_to_the_window() {
    let go = AtomicBool::new(false);
    let (size, small) = ([1280, 1280], [1092, 1092]);
    for (provider, model, seen) in [
        ("anthropic", "sees-all", small),
        ("openrouter", "anthropic/sees-all", small),
        ("openai", "sees-all", size),
    ] {
        let end = seen[0] - 1;
        let drag =
            |x: u32| json!({"action":{"version":1,"kind":"drag","app":"Notes","x":0,"y":546,"end_x":x,"end_y":end}});
        let past = drag(end + 1);
        let (port, server) = serve(vec![
            says(provider, &drag(end)),
            says(provider, &json!({"done":"Moved"})),
            says(provider, &past),
        ]);
        let spec = launch(provider, model, false);
        let mut planner = asked(&spec);
        let answer = see(&mut planner, port, &window(size), &go);
        let y = if seen == size { 546 } else { 640 };
        let moved =
            json!({"version":1,"kind":"drag","app":"Notes","x":0,"y":y,"end_x":size[0] - 1,"end_y":size[1] - 1});
        assert!(
            matches!(answer, Ok(Turn::Action(action)) if action == moved),
            "{provider}"
        );
        planner.verification("Dragged", &go).unwrap();
        assert!(matches!(see(&mut planner, port, &window(size), &go), Ok(Turn::Done(_))));
        // The picture after a 413 has the same size, and a point outside of it is no answer.
        let mut planner = asked(&spec);
        planner.sight = Sight::small(&spec);
        assert!(see(&mut planner, port, &busy(size), &go).is_err());

        let sent = server.join().unwrap();
        assert_eq!(sent.len(), 3);
        for (at, sent) in sent.iter().enumerate() {
            let (media, data, _, rest) = picture(provider, &sent.body);
            if (provider, media) == ("openai", "image/png") {
                assert_eq!(data, window(size));
            } else {
                assert_eq!((media, jpeg_size(&data)), ("image/jpeg", seen), "{provider} {at}");
            }
            let rules = rest.get("system").unwrap_or(&rest["messages"][0]["content"]);
            let line = format!("The image is {}x{} pixels.", seen[0], seen[1]);
            assert!(rules.as_str().unwrap().contains(&line), "{provider}");
        }
        // The model reads its own points again, not the window's.
        let user = sent[1].body["messages"].as_array().unwrap().last().unwrap()["content"][0]["text"].clone();
        let input: Value = serde_json::from_str(user.as_str().unwrap()).unwrap();
        assert_eq!(input["recent_steps"][1]["action"], drag(end)["action"]);
    }
}

#[test]
fn a_request_found_too_large_is_sent_once_more_with_a_smaller_picture() {
    let go = AtomicBool::new(false);
    let large = || ("413 Payload Too Large", String::new());
    let size = [480, 320];
    for provider in ["google", "anthropic"] {
        let (port, server) = serve(vec![
            large(),
            says(provider, &read()),
            says(provider, &json!({"done":"Read"})),
        ]);
        let mut planner = asked(&launch(provider, "sees-less", false));
        assert_eq!(planner.remaining, MAX_TURNS - 1);
        let image = busy(size);
        assert!(matches!(see(&mut planner, port, &image, &go), Ok(Turn::Action(_))));
        assert_eq!(planner.remaining, MAX_TURNS - 3, "both requests count");
        // The next picture is small from the start.
        assert!(matches!(see(&mut planner, port, &image, &go), Ok(Turn::Done(_))));
        let sent = server.join().unwrap();
        let chars: Vec<_> = sent.iter().map(|sent| picture(provider, &sent.body).2).collect();
        assert_eq!(chars.len(), 3);
        assert!(
            chars[1] <= 192 * 1024 && chars[1] < chars[0] && chars[2] == chars[1],
            "{chars:?}"
        );
        let (media, data, _, _) = picture(provider, &sent[1].body);
        assert_eq!((media, jpeg_size(&data)), ("image/jpeg", size));
    }
    // As in Python, a window that no quality brings under the smaller limit still goes.
    let (port, server) = serve(vec![says("google", &read())]);
    let mut planner = asked(&launch("google", "sees-less", false));
    planner.sight = Sight::small(&launch("google", "sees-less", false));
    assert!(see(&mut planner, port, &busy([1280, 800]), &go).is_ok());
    let sent = server.join().unwrap();
    let (media, data, chars, _) = picture("google", &sent[0].body);
    assert_eq!((media, jpeg_size(&data)), ("image/jpeg", [1280, 800]));
    assert!(chars <= URL_BUDGET);
    // A second refusal ends the task, whatever the picture.
    let (port, server) = serve(vec![large(), large()]);
    let mut planner = asked(&launch("google", "sees-less", false));
    let answer = see(&mut planner, port, &busy(size), &go);
    assert_eq!(answer.err(), Some(failure::TOO_LARGE));
    planner.cut_off();
    assert_eq!(planner.remaining, MAX_TURNS - 3);
    assert_eq!(server.join().unwrap().len(), 2);
    // Without a request left, or a picture that can get smaller, there is one request.
    for (image, remaining) in [(busy(size), 1), (window([60, 40]), MAX_TURNS - 1)] {
        let (port, server) = serve(vec![large()]);
        let mut planner = asked(&launch("google", "sees-less", false));
        planner.remaining = remaining;
        let answer = see(&mut planner, port, &image, &go);
        assert_eq!(answer.err(), Some(failure::TOO_LARGE));
        assert_eq!(server.join().unwrap().len(), 1);
    }
}

#[test]
fn a_model_that_takes_no_picture_gets_the_captions_once_and_is_not_shown_another() {
    let go = AtomicBool::new(false);
    for (at, provider) in PROVIDERS.into_iter().enumerate() {
        let launch = launch(provider, &format!("blind-{at}"), false);
        let (port, server) = serve(vec![
            ("400 Bad Request", BLIND.into()),
            says(provider, &read()),
            says(provider, &json!({"done":"Read"})),
        ]);
        let mut planner = asked(&launch);
        assert!(planner.sees() && takes(&launch));
        assert!(matches!(
            see(&mut planner, port, &window([90, 60]), &go),
            Ok(Turn::Action(_))
        ));
        assert_eq!(planner.remaining, MAX_TURNS - 3, "both requests count");
        // The session now asks to share a caption only, here and in every later task.
        assert!(!planner.sees() && !takes(&launch) && planner.batch_capacity(20) == 0);
        assert!(!asked(&launch).sees());
        let next = planner.next_with(Some("Notes again"), None, &go, async |client, target, request, stop| {
            let Destination::Cloud(route) = target else {
                panic!("expected a hosted model")
            };
            let (body, expect) = request.text()?;
            here(route, port).send(client, body, &expect, stop, None).await
        });
        assert!(matches!(next, Ok(Turn::Done(_))));
        let sent = server.join().unwrap();
        picture(provider, &sent[0].body);
        for sent in &sent[1..] {
            let rules = sent.body.get("system").unwrap_or(&sent.body["messages"][0]["content"]);
            assert!(rules.as_str().unwrap().starts_with(RULES));
            assert!(sent.body["messages"].as_array().unwrap().last().unwrap()["content"].is_string());
            assert!(!sent.body.to_string().contains(KEY));
        }
    }
}

#[test]
fn a_background_task_ends_with_its_reason_when_the_model_takes_no_pictures() {
    use crate::native_agent::background_drive::{HANDOFF_EDITOR, MULTI_EDITOR_BAR};
    let go = AtomicBool::new(false);
    for (marker, flag) in [("--cloud-bar", MULTI_EDITOR_BAR), ("--cloud-handoff", HANDOFF_EDITOR)] {
        let mut spec = launch("custom", &format!("blind{flag}"), false);
        spec.args[1] = marker.into();
        spec.args.push(flag.into());
        // One request. The captions of a window that is covered say too little to go on with.
        let (port, server) = serve(vec![("400 Bad Request", BLIND.into())]);
        let mut planner = Planner::new(&spec, "Save the note").unwrap();
        let look = json!({"version":1,"kind":"read","app":"Notes","view":"image"});
        let first = planner.next_with(None, None, &go, async |_, _, _, _| Ok(Turn::Action(look.clone())));
        assert!(first.is_ok());
        assert_eq!(see(&mut planner, port, &window([90, 60]), &go).err(), Some(REFUSED));
        assert_eq!(server.join().unwrap().len(), 1);
        assert!(!takes(&spec));
        assert_eq!(Planner::new(&spec, "Save the note").err(), Some(NEEDS_PICTURES));
    }
}

#[test]
fn a_refusal_never_leads_to_a_third_request_and_its_text_is_not_shown() {
    let go = AtomicBool::new(false);
    let refused = || ("400 Bad Request", BLIND.to_owned());
    let size = [480, 320];
    // Refused as captions too.
    let (port, server) = serve(vec![refused(), refused()]);
    let mut planner = asked(&launch("custom", "blind-twice", false));
    let reason = see(&mut planner, port, &window([90, 60]), &go).err().unwrap();
    assert!(!reason.contains("private"));
    assert_eq!(server.join().unwrap().len(), 2);
    // Too large, and then refused for good. The one repeat is used up.
    let large = ("413 Payload Too Large", String::new());
    let (port, server) = serve(vec![large, refused()]);
    let spec = launch("custom", "blind-and-small", false);
    let answer = see(&mut asked(&spec), port, &busy(size), &go);
    assert_eq!(answer.err(), Some(TAKES_NONE));
    assert!(!takes(&spec), "the next task starts with captions");
    assert_eq!(server.join().unwrap().len(), 2);
    // Any other refusal says nothing about pictures and is not tried again.
    for (status, said) in [
        ("400 Bad Request", r#"{"error":"image exceeds the maximum size"}"#),
        ("401 Unauthorized", r#"{"error":"private text"}"#),
        ("429 Too Many Requests", BLIND),
        ("503 Service Unavailable", ""),
    ] {
        let (port, server) = serve(vec![(status, said.to_owned())]);
        let spec = launch("custom", "sees-all", false);
        let reason = see(&mut asked(&spec), port, &window([90, 60]), &go).err().unwrap();
        assert!(!reason.contains("private") && !reason.contains("exceeds"));
        assert!(takes(&spec), "{status}");
        assert_eq!(server.join().unwrap().len(), 1);
    }
}

#[test]
fn a_stop_during_the_upload_ends_it_and_sends_nothing_else() {
    let (listener, port) = listen();
    let stop = Arc::new(AtomicBool::new(false));
    let pressed = stop.clone();
    let server = spawn(move || {
        let mut stream = accept(&listener, Duration::from_secs(20)).unwrap();
        let (head, body) = head(&mut stream);
        assert!(head.starts_with("POST /v1 "));
        pressed.store(true, Ordering::Release);
        // The other side hangs up. No answer was given to it.
        let (mut size, mut part) = (body.len(), vec![0; 64 * 1024]);
        while let Ok(count @ 1..) = stream.read(&mut part) {
            size += count;
        }
        assert!(accept(&listener, Duration::from_millis(200)).is_none());
        size
    });
    let mut planner = asked(&launch("openai", "sees-all", false));
    let began = Instant::now();
    let answer = see(&mut planner, port, &busy([1280, 800]), &stop);
    assert_eq!(answer.err(), Some(STOPPED));
    assert!(began.elapsed() < Duration::from_secs(8));
    assert!(server.join().unwrap() < 1024 * 1024);
    // The request may have arrived, so it counts. Only a new read can go on.
    planner.cut_off();
    assert_eq!(planner.remaining, MAX_TURNS - 2);
}

#[test]
fn nothing_goes_out_without_an_approved_picture_of_the_named_app() {
    // Nothing listens here, and the key check comes before the connection.
    let never = async |_: &Client, _: &Destination, _: Request, _: &AtomicBool| panic!("a request was made");
    let go = AtomicBool::new(false);
    let spec = launch("openai", "sees-all", false);
    let shot = |app: &str| Some(WindowImage::fixture(app, window([90, 60])).unwrap());
    let mut planner = Planner::new(&spec, "Save the note").unwrap();
    assert_eq!(
        planner.next_with(None, shot("Notes"), &go, never).err(),
        Some(READ_FIRST)
    );
    // Another app's window, a read without its picture, and a stop that came first.
    assert!(asked(&spec).next_with(Some("Mail"), shot("Mail"), &go, never).is_err());
    assert_eq!(
        asked(&spec).next_with(Some("Notes"), None, &go, never).err(),
        Some(READ_FIRST)
    );
    let stopped = AtomicBool::new(true);
    assert_eq!(
        asked(&spec)
            .next_with(Some("Notes"), shot("Notes"), &stopped, never)
            .err(),
        Some(STOPPED)
    );
    // Words of the task that are the key keep the whole request here.
    let mut planner = asked(&spec);
    planner.conversation.goal = format!("Type {KEY} there");
    assert_eq!(see(&mut planner, 9, &window([90, 60]), &go).err(), Some(KEY_IN_TASK));
}

#[test]
fn a_guide_sends_the_picture_and_points_into_it() {
    let go = AtomicBool::new(false);
    let plan = json!({"app":"Notes","step":{"kind":"click","title":"Click File","x":12,"y":7}});
    let click = json!({"action":{"version":1,"kind":"click","app":"Notes","x":1,"y":1}});
    for provider in ["openrouter", "anthropic"] {
        let (port, server) = serve(vec![says(provider, &plan)]);
        let mut planner = asked(&launch(provider, "sees-all", true));
        let answer = see(&mut planner, port, &window([90, 60]), &go);
        let Ok(Turn::GuideStep(step)) = answer else {
            panic!("no step from {provider}")
        };
        assert_eq!((step.title.as_str(), step.place), ("Click File", Place::Point([12, 7])));
        let sent = server.join().unwrap();
        let (_, _, _, rest) = picture(provider, &sent[0].body);
        let rules = rest.get("system").unwrap_or(&rest["messages"][0]["content"]);
        let rules = rules.as_str().unwrap();
        assert!(rules.contains("one approved picture") && !rules.contains("only a short caption"));
        assert!(rules.contains("90x60 pixels") && !rules.contains(&batch::rules(1)));
        // The words stay without a point beside the picture.
        let beside = json!({"app":"Notes","step":{"title":"Click File","x":90,"y":7}});
        let (port, server) = serve(vec![says(provider, &beside)]);
        let mut planner = asked(&launch(provider, "sees-all", true));
        let answer = see(&mut planner, port, &window([90, 60]), &go);
        assert!(matches!(answer, Ok(Turn::GuideStep(step)) if step.place == Place::Unknown));
        server.join().unwrap();
        // An input is no step of a guide.
        let (port, server) = serve(vec![says(provider, &click)]);
        let mut planner = asked(&launch(provider, "sees-all", true));
        assert!(see(&mut planner, port, &window([90, 60]), &go).is_err());
        assert_eq!(server.join().unwrap().len(), 1);
    }
    // Refused, it goes on with the caption as a guide always did.
    let (port, server) = serve(vec![("404 Not Found", BLIND.into()), says("custom", &plan)]);
    let mut planner = asked(&launch("custom", "blind-guide", true));
    let answer = see(&mut planner, port, &window([90, 60]), &go);
    assert!(matches!(answer, Ok(Turn::GuideStep(step)) if step.place == Place::Unknown));
    let sent = server.join().unwrap();
    let rules = sent[1].body["messages"][0]["content"].as_str().unwrap();
    assert!(rules.starts_with(&guide::rules(guide::Evidence::Caption)));
}

#[test]
fn a_checked_plan_needs_the_picture_and_starts_with_a_read_on_this_pc() {
    let go = AtomicBool::new(false);
    let plan = json!({"run_plan":{"app":"Notes","steps":[{"kind":"click","title":"Open","label":"Open",
        "expect":{"kind":"tree_text","text":"Ready"}}]}});
    let (port, server) = serve(vec![says("openai", &plan)]);
    let mut planner = asked(&launch("openai", "sees-all", false));
    let answer = see(&mut planner, port, &window([900, 600]), &go);
    assert!(matches!(answer, Ok(Turn::Action(read)) if read["view"] == "tree" && read["full"] == true));
    assert!(planner.checking_plan());
    assert_eq!(server.join().unwrap().len(), 1);
    // The same answer to a request without a picture is refused.
    let mut planner = Planner::new(&launch("openai", "sees-all", false), "Save the note").unwrap();
    planner.enable_bar_plans();
    let (_, reply) = says("openai", &plan);
    let blind = planner.next_with(None, None, &go, async |_, target, request, _| {
        let Destination::Cloud(route) = target else {
            panic!("expected a hosted model")
        };
        let (_, expect) = request.text()?;
        route.answer(reply.as_bytes(), None, &expect)
    });
    assert!(blind.is_err());
}

#[test]
fn only_words_about_the_model_itself_count_as_a_refusal_of_pictures() {
    for said in [
        "No endpoints found that support image input",
        "Invalid content type. image_url is only supported by certain models.",
        "unknown variant `image_url`, expected `text`",
        "chosen-model is not a multimodal model",
        "At most 0 image(s) may be provided in one prompt.",
        "image input is not supported - hint: you may need to provide the mmproj",
        "This model does not support images",
        "Model does not support image input.",
        "The model doesn't accept image_url content",
        "Images are not supported by this model",
        "messages[1].content must be a string",
    ] {
        assert!(takes_none(400, said.as_bytes()), "{said}");
        for other in [401, 402, 403, 408, 413, 429, 503] {
            assert!(!takes_none(other, said.as_bytes()));
        }
    }
    for said in [
        "",
        "image exceeds 5 MB maximum",
        "The image could not be processed",
        "Unsupported image format",
        "This model does not support image sizes over 2000 pixels",
        "This model does not support images with more than 2000 pixels a side",
        "The model cannot process images at this resolution",
        "The image size is not supported",
        "This image is not supported",
        "model must be a string",
        "At most 10 images may be provided",
        "response_format is not supported by this model",
        "No endpoints found for this model",
    ] {
        assert!(!takes_none(400, said.as_bytes()), "{said}");
    }
}
