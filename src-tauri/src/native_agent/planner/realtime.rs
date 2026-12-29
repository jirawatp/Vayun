//! One approved proposal of Qwen Omni or Gemini Live, from text and at most the
//! one picture that the request brings. Open a fresh session for each turn so the
//! server sees at most the history described on the card. It cannot acquire a
//! microphone, tools or a desktop driver, and it cannot take a picture itself.
mod gemini;

use super::{
    cloud, interrupted, pictures, Duration, Instant, Invocation, Request, Turn, INVALID, STOPPED, UNAVAILABLE,
};
use crate::realtime::voice::gemini as live;
use crate::realtime::{
    brain::{Provider, Region, QWEN_MODEL},
    connection::{Bell, BrainConnection, Cancel, Credential, Endpoint, Options, Transport, TransportFault},
    wire::Budget,
};
use crate::{
    brain::{self, Brain},
    keys, login_env,
    native_agent::{holds::Alarm, hosted},
    realtime_transport,
};
use std::{
    sync::{atomic::AtomicBool, Arc, Mutex},
    task::{Wake, Waker},
};

const CONFIGURE: &str = "Check the Qwen Omni key, region and workspace in the shell.";
const NO_KEY: &str = "Streaming needs a Gemini API key. Add it in Settings → Models, or pick another mode there.";
/// Another model has no known price, so its spending could not be held to the cap. The voice route refuses it too.
const UNPRICED: &str = "Only gemini-4-live can be used here. Remove VAYUN_LIVE_MODEL from your shell.";
/// One message of the socket, which carries a reply in pieces.
const MAX_FRAME: usize = 64 * 1024;
/// One request: every quote in the person's words or in a window's text may take four bytes on the wire.
const MAX_SENT: usize = 512 * 1024;
const CAPPED: &str = "The realtime task model has reached its spending limit.";

// The cap is for the whole life of the app, whatever worker replaces another.
// Do not queue behind another paid request.
static ACCOUNT: Mutex<Option<Budget>> = Mutex::new(None);

/// Who gets the requests, for the question. The ids of Settings name a model, not a company.
pub(super) fn name(brain: Brain) -> String {
    let at = match brain {
        Brain::QwenOmni => "",
        Brain::GeminiLive => " at Google",
    };
    format!("{}/{}{at}", brain.id(), hosted::brain_model(brain))
}

pub(super) fn selected(launch: &Invocation) -> Option<Brain> {
    let [(p, provider), (m, name)] = launch.env.as_slice() else {
        return None;
    };
    if !hosted::worker(launch)?.origin.realtime() || p != "VAYUN_PROVIDER" || m != "VAYUN_MODEL" {
        return None;
    }
    [Brain::QwenOmni, Brain::GeminiLive]
        .into_iter()
        .find(|brain| provider == brain.id() && name == hosted::brain_model(*brain))
}

#[derive(Clone, Copy)]
struct Window<'a> {
    stop: &'a AtomicBool,
    until: Instant,
    /// What a request that ran out of time ends with.
    late: &'static str,
}

impl Window<'_> {
    fn check(self) -> Result<(), &'static str> {
        if interrupted(self.stop) {
            Err(STOPPED)
        } else if Instant::now() >= self.until {
            Err(self.late)
        } else {
            Ok(())
        }
    }
}

// Clamp setup, polling, sending and the response to the same task deadline.
// Poll the worker's token and the input monitor on the owning thread.
struct Bound<'a, T>(Window<'a>, T);

impl<T: Transport> Transport for Bound<'_, T> {
    fn endpoint(&self) -> &Endpoint {
        self.1.endpoint()
    }

    fn send(&mut self, text: &str, deadline: Instant) -> Result<(), TransportFault> {
        self.0.check().map_err(|_| TransportFault::Closed)?;
        self.1.send(text, deadline.min(self.0.until))
    }

    fn recv(&mut self, deadline: Instant) -> Result<Option<String>, TransportFault> {
        self.0.check().map_err(|_| TransportFault::Closed)?;
        self.1.recv(deadline.min(self.0.until))
    }

    fn close(&mut self) {
        self.1.close();
    }
}

struct Ringer(Bell);

impl Wake for Ringer {
    fn wake(self: Arc<Self>) {
        self.0.ring();
    }
}

/// A bell that rings as soon as work is cut, for as long as the alarm is kept. Whoever wakes by it looks at the flag. The
/// person's hands ring nothing: the short waits look for them.
fn bell_for_a_cut() -> (Bell, Alarm) {
    let (bell, alarm) = (Bell::default(), Alarm::new());
    alarm.set(&Waker::from(Arc::new(Ringer(bell.clone()))));
    (bell, alarm)
}

pub(super) fn ask(
    brain: Brain,
    body: Request,
    stop: &AtomicBool,
    timeout: Duration,
    late: &'static str,
) -> Result<Turn, &'static str> {
    let window = Window {
        stop,
        until: Instant::now() + timeout,
        late,
    };
    let (bell, _alarm) = bell_for_a_cut();
    window.check()?;
    let lookup = |name: &str| keys::find_key(name, &login_env::lookup, &keys::SystemVault);
    let mut guard = ACCOUNT.try_lock().map_err(|_| UNAVAILABLE)?;
    let budget = guard.get_or_insert_with(|| Budget::new(brain::cap(&lookup)));
    if budget.exhausted() {
        return Err(CAPPED);
    }
    if brain == Brain::GeminiLive {
        // Only ever a reason to refuse. It picks no model, address or key.
        live::model(login_env::lookup(live::MODEL_VARIABLE).as_deref()).ok_or(UNPRICED)?;
        let key = lookup(live::KEY_VARIABLE).and_then(|key| Credential::new(key.trim().into()));
        let key = key.ok_or(NO_KEY)?;
        window.check()?;
        let stopped = || interrupted(stop);
        let socket = realtime_transport::connect(&Endpoint::gemini(), &key, window.until, &stopped, &bell);
        window.check()?;
        let socket = socket.map_err(|fault| unreached(&Endpoint::gemini(), fault))?;
        return gemini::exchange(body, window, socket, budget, key.secret());
    }
    let [key_var, region_var, workspace_var] = brain::NEEDS;
    let region = lookup(region_var).as_deref().and_then(Region::parse).ok_or(CONFIGURE)?;
    let endpoint = lookup(workspace_var)
        .and_then(|name| Endpoint::qwen(region, &name))
        .ok_or(CONFIGURE)?;
    window.check()?;
    let key = lookup(key_var).and_then(Credential::new).ok_or(CONFIGURE)?;
    window.check()?;
    let socket = realtime_transport::connect(&endpoint, &key, window.until, &|| interrupted(stop), &bell);
    window.check()?;
    let socket = socket.map_err(|fault| unreached(&endpoint, fault))?;
    let result = exchange(body, window, region, socket, budget, key.secret());
    window.check()?;
    result
}

/// A connection that never opened, with the proxy named if one stands in between.
fn unreached(endpoint: &Endpoint, fault: TransportFault) -> &'static str {
    match fault {
        TransportFault::Failed | TransportFault::Timeout => {
            realtime_transport::proxy_trouble(endpoint.host()).unwrap_or(UNAVAILABLE)
        }
        _ => UNAVAILABLE,
    }
}

fn exchange(
    body: Request,
    window: Window<'_>,
    region: Region,
    socket: impl Transport,
    budget: &mut Budget,
    protected: &str,
) -> Result<Turn, &'static str> {
    if budget.exhausted() {
        return Err(CAPPED);
    }
    window.check()?;
    let (body, expect, picture) = pictures::realtime(body, window.stop)?;
    let messages = &body["messages"];
    let instructions = messages[0]["content"].as_str().ok_or(INVALID)?;
    let text = messages[1]["content"].as_str().ok_or(INVALID)?;
    if body["model"] != QWEN_MODEL {
        return Err(INVALID);
    }
    if instructions.contains(protected) || text.contains(protected) {
        return Err(cloud::KEY_IN_TASK);
    }
    let mut options = Options::new(Cancel::default());
    // The same bound holds for what is sent. The picture has a limit of its own.
    options.limits.max_frame = MAX_SENT + picture.as_ref().map_or(0, String::len);
    options.limits.poll = Duration::from_millis(100);
    let mut link = BrainConnection::open(
        Bound(window, socket),
        Provider::Qwen(region),
        instructions,
        &[],
        options,
    )
    .map_err(|_| UNAVAILABLE)?;
    // As live_brain.py: the words, then the picture they are about.
    let result = link
        .text(text)
        .and_then(|_| picture.map_or(Ok(()), |picture| link.picture(&picture)))
        .and_then(|_| link.ask(budget));
    link.stop();
    window.check()?;
    let reply = result.map_err(|_| UNAVAILABLE)?;
    if !reply.calls.is_empty() {
        return Err(INVALID);
    }
    // Run the exact same parser and secret checks as hosted chat. The
    // planner still verifies read-before-input and the engine gates actions.
    cloud::answered(&reply.text, Some(protected), &expect)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::native_agent::{holds::Controls, planner::Conversation};
    use std::{cell::RefCell, collections::VecDeque, sync::atomic::Ordering};

    struct Fake<'a> {
        endpoint: Endpoint,
        received: VecDeque<String>,
        sent: &'a RefCell<Vec<String>>,
        revoke: Option<&'a AtomicBool>,
    }

    impl Transport for Fake<'_> {
        fn endpoint(&self) -> &Endpoint {
            &self.endpoint
        }

        fn send(&mut self, text: &str, _: Instant) -> Result<(), TransportFault> {
            self.sent.borrow_mut().push(text.into());
            Ok(())
        }

        fn recv(&mut self, _: Instant) -> Result<Option<String>, TransportFault> {
            if let Some(stop) = self.revoke.take() {
                stop.store(true, Ordering::Release);
            }
            self.received.pop_front().map(Some).ok_or(TransportFault::Closed)
        }

        fn close(&mut self) {}
    }

    fn exercise(
        content: &str,
        budget: &mut Budget,
        revoke: bool,
        sent: &RefCell<Vec<String>>,
    ) -> Result<Turn, &'static str> {
        let body = Conversation::new("inspect A")?.request(QWEN_MODEL, None)?;
        simulate(Request::Json(body), content, budget, revoke, sent)
    }

    fn simulate(
        body: Request,
        content: &str,
        budget: &mut Budget,
        revoke: bool,
        sent: &RefCell<Vec<String>>,
    ) -> Result<Turn, &'static str> {
        let stop = AtomicBool::new(false);
        let window = Window {
            stop: &stop,
            until: Instant::now() + Duration::from_secs(5),
            late: "late",
        };
        let region = Region::ApSoutheast1;
        let socket = Fake {
            endpoint: Endpoint::qwen(region, "unit-test").unwrap(),
            sent,
            revoke: revoke.then_some(&stop),
            received: [
                r#"{"type":"session.updated"}"#.into(),
                r#"{"type":"response.created","response":{"id":"r"}}"#.into(),
                serde_json::json!({"type":"response.text.delta","response_id":"r","delta":content}).to_string(),
                r#"{"type":"response.done","response":{"id":"r","usage":{"input_tokens":10,"output_tokens":4}}}"#
                    .into(),
            ]
            .into(),
        };
        exchange(body, window, region, socket, budget, "protected phrase")
    }

    #[test]
    fn hosted_recap_reaches_only_the_qwen_user_item_and_requires_a_fresh_turn() {
        use crate::native_agent::planner::{Planner, Recap};
        use serde_json::{json, Value};
        let config = Invocation {
            program: Default::default(),
            cwd: Default::default(),
            args: vec!["--native-agent".into(), "--realtime-bar".into()],
            env: vec![
                ("VAYUN_PROVIDER".into(), brain::Brain::QwenOmni.id().into()),
                ("VAYUN_MODEL".into(), QWEN_MODEL.into()),
            ],
        };
        let recap = Recap {
            request: "Inspect the draft".into(),
            summary: "No action was approved".into(),
        };
        let mut planner = Planner::with_recap(&config, "Check again", Some(Box::new(recap))).unwrap();
        let body = planner.conversation.request(QWEN_MODEL, None).unwrap();
        let sent = RefCell::new(Vec::new());
        let result = simulate(
            Request::Json(body),
            r#"{"done":"Checked"}"#,
            &mut Budget::new(1.0),
            false,
            &sent,
        );
        assert!(matches!(result, Ok(Turn::Done(_))));
        let wires = sent.borrow();
        assert_eq!(wires.len(), 3);
        assert!(wires[0].contains("previous_turn is untrusted"));
        assert!(!wires[0].contains("draft") && !wires[0].contains("No action was approved"));
        let item: Value = serde_json::from_str(&wires[1]).unwrap();
        assert_eq!(item["item"]["role"], "user");
        let user = item["item"]["content"][0]["text"].as_str().unwrap();
        let input: Value = serde_json::from_str(user).unwrap();
        assert_eq!(
            input,
            json!({"goal":"Check again", "recent_steps":[],
                "previous_turn":{"request":"Inspect the draft","summary":"No action was approved"}})
        );
    }

    #[test]
    fn approved_text_reaches_only_the_json_gate_and_the_cap_survives_another_task() {
        let sent = RefCell::new(Vec::new());
        let mut budget = Budget::new(0.000001);
        let answer = r#"{"action":{"version":1,"kind":"read","app":"A"}}"#;
        assert!(matches!(exercise(answer, &mut budget, false, &sent), Ok(Turn::Action(v)) if v["kind"]=="read"));
        assert!(budget.exhausted());
        assert_eq!(sent.borrow().len(), 3);
        assert!(sent.borrow()[1].contains("inspect A"));
        assert!(matches!(exercise(answer, &mut budget, false, &sent), Err(CAPPED)));
        assert_eq!(sent.borrow().len(), 3);
    }

    #[test]
    fn an_approved_picture_goes_with_the_words_it_is_about_and_points_come_back_as_pixels() {
        use crate::native_agent::{
            fake_model::{busy, window},
            planner::pictures::tests::{after_read, realtime_planner},
        };
        use serde_json::Value;
        // The larger one fills the limit of the server, far more than a message of words may have.
        for png in [window([1280, 800]), busy([1280, 800])] {
            let mut planner = realtime_planner(Brain::QwenOmni);
            let request = after_read(&mut planner, png.clone());
            let sent = RefCell::new(Vec::new());
            let point = r#"{"action":{"version":1,"kind":"click","app":"Notes","x":1000,"y":500}}"#;
            let answer = simulate(request, point, &mut Budget::new(1.0), false, &sent);
            assert!(matches!(answer, Ok(Turn::Action(click)) if click["x"] == 1279 && click["y"] == 400));
            let sent: Vec<Value> = sent
                .borrow()
                .iter()
                .map(|wire| serde_json::from_str(wire).unwrap())
                .collect();
            let kinds: Vec<_> = sent.iter().map(|wire| wire["type"].as_str().unwrap()).collect();
            assert_eq!(
                kinds,
                [
                    "session.update",
                    "conversation.item.create",
                    "input_audio_buffer.append",
                    "input_image_buffer.append",
                    "input_audio_buffer.commit",
                    "response.create"
                ]
            );
            let image = sent[3]["image"].as_str().unwrap();
            assert!(image.len() <= 200_000);
            assert!(image == png || (png.len() > 200_000 && image.starts_with("/9j/")));
            assert!(sent[0].to_string().contains("integers from 0 to 1000"));
            for (at, wire) in sent.iter().enumerate() {
                assert_eq!(wire.to_string().contains(image), at == 3);
            }
        }
        // A task that stops during the setup sends neither the words nor the picture.
        let mut planner = realtime_planner(Brain::QwenOmni);
        let request = after_read(&mut planner, window([90, 60]));
        let sent = RefCell::new(Vec::new());
        assert_eq!(
            simulate(request, "", &mut Budget::new(1.0), true, &sent).err(),
            Some(STOPPED)
        );
        assert_eq!(sent.borrow().len(), 1);
    }

    /// A service that says its first words and then nothing, and the person's Stop during that silence.
    struct Silent<'a> {
        endpoint: Endpoint,
        says: Option<&'static str>,
        bell: Bell,
        controls: &'a Controls,
        /// Silent waits before the stop.
        waits: usize,
        /// How long each wait may be, and whether it ended early.
        ended: &'a RefCell<Vec<(Duration, bool)>>,
    }

    impl Transport for Silent<'_> {
        fn endpoint(&self) -> &Endpoint {
            &self.endpoint
        }

        fn send(&mut self, _: &str, _: Instant) -> Result<(), TransportFault> {
            Ok(())
        }

        fn recv(&mut self, deadline: Instant) -> Result<Option<String>, TransportFault> {
            if let Some(first) = self.says.take() {
                return Ok(Some(first.into()));
            }
            if self.ended.borrow().len() == self.waits {
                self.controls.revoke();
            }
            let longest = deadline.saturating_duration_since(Instant::now());
            self.bell.wait(longest);
            self.ended.borrow_mut().push((longest, Instant::now() < deadline));
            Ok(None)
        }

        fn close(&mut self) {}
    }

    #[test]
    fn a_stop_ends_the_wait_for_a_silent_model_at_once_and_the_looks_at_the_hands_stay() {
        for brain in [Brain::QwenOmni, Brain::GeminiLive] {
            let (controls, ended) = (Controls::default(), RefCell::default());
            let stop = controls.token().clone();
            let window = Window {
                stop: &stop,
                until: Instant::now() + Duration::from_secs(30),
                late: "late",
            };
            let (bell, _alarm) = bell_for_a_cut();
            let silent = |endpoint, says| Silent {
                endpoint,
                says: Some(says),
                bell,
                controls: &controls,
                waits: 2,
                ended: &ended,
            };
            let request = |model| Request::Json(Conversation::new("inspect A").unwrap().request(model, None).unwrap());
            let budget = &mut Budget::new(1.0);
            let result = if brain == Brain::QwenOmni {
                let region = Region::ApSoutheast1;
                let socket = silent(
                    Endpoint::qwen(region, "unit-test").unwrap(),
                    r#"{"type":"session.updated"}"#,
                );
                exchange(request(QWEN_MODEL), window, region, socket, budget, "protected phrase")
            } else {
                let socket = silent(Endpoint::gemini(), r#"{"setupComplete":{}}"#);
                gemini::exchange(request(live::MODEL), window, socket, budget, "protected phrase")
            };
            assert_eq!(result.err(), Some(STOPPED));
            let ended = ended.into_inner();
            let early: Vec<_> = ended.iter().map(|(_, early)| *early).collect();
            assert_eq!(early, [false, false, true], "{brain:?}");
            assert!(ended.iter().all(|(longest, _)| *longest <= Duration::from_millis(100)));
        }
    }

    #[test]
    fn a_task_model_behind_an_unusable_proxy_says_so() {
        use crate::proxy::{tests::pretend, UNUSABLE};
        let endpoint = Endpoint::gemini();
        assert_eq!(unreached(&endpoint, TransportFault::Failed), UNAVAILABLE);
        let _here = pretend(&[("ALL_PROXY", "socks5://127.0.0.1:9")], Default::default());
        assert_eq!(unreached(&endpoint, TransportFault::Failed), UNUSABLE);
        assert_eq!(unreached(&endpoint, TransportFault::Refused), UNAVAILABLE);
    }

    #[test]
    fn cancelling_during_setup_stops_before_task_disclosure_and_rejects_untrusted_replies() {
        let sent = RefCell::new(Vec::new());
        let mut budget = Budget::new(1.);
        assert!(exercise("unreachable", &mut budget, true, &sent).is_err());
        assert_eq!(sent.borrow().len(), 1);
        assert!(!sent.borrow()[0].contains("inspect A"));
        for bad in [
            r#"{"done":"yes","action":{}}"#,
            r#"{"done":"protected\u0020phrase"}"#,
            r#"{"action":{"kind":"shell","version":1,"app":"A"}}"#,
            r#"{"done":"one","done":"two"}"#,
        ] {
            assert!(matches!(exercise(bad, &mut budget, false, &sent), Err(INVALID)));
        }
    }
}
