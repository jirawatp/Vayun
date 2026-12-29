//! For the session's tests: written answers in place of the model that a worker names. The request and the reading of
//! each answer are the real ones. Nothing is sent.
use super::*;
use std::collections::VecDeque;

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub(in crate::native_agent) enum To {
    ThisPc,
    Chat,
    Realtime,
}

pub(in crate::native_agent) struct Sent {
    pub(in crate::native_agent) to: To,
    pub(in crate::native_agent) picture: bool,
    pub(in crate::native_agent) wire: String,
}

#[derive(Default)]
pub(in crate::native_agent) struct Scripted {
    pub(in crate::native_agent) answers: VecDeque<Value>,
    pub(in crate::native_agent) sent: Vec<Sent>,
}

impl Planner {
    pub(in crate::native_agent) fn next_scripted(
        &mut self,
        feedback: Option<&str>,
        image: Option<WindowImage>,
        model: &mut Scripted,
        cancelled: &AtomicBool,
    ) -> Result<Turn, &'static str> {
        self.scripted = true;
        self.next_with(feedback, image, cancelled, async |_, destination, request, _| {
            let content = model.answers.pop_front().expect("one request too many").to_string();
            let to = match destination {
                Destination::Local(_) => To::ThisPc,
                Destination::Cloud(_) => To::Chat,
                Destination::Realtime(_) => To::Realtime,
            };
            let mut note = |picture, wire| model.sent.push(Sent { to, picture, wire });
            match request {
                Request::Picture(shown) => {
                    assert_ne!(to, To::ThisPc);
                    note(true, shown.body.to_string());
                    shown.expect.read(&content).or_else(|| nothing(&content))
                }
                Request::LocalVisual(wire, frame) => {
                    assert_eq!(to, To::ThisPc);
                    note(frame.is_some(), String::from_utf8(wire).unwrap());
                    let reply = json!({"choices":[{"finish_reason":"stop",
                        "message":{"role":"assistant","content":content}}]});
                    decode_local(reply.to_string().as_bytes(), frame).or_else(|| nothing(&content))
                }
                Request::Lookup(body) => {
                    assert_eq!(to, To::ThisPc);
                    note(false, body.to_string());
                    let reply = json!({"choices":[{"finish_reason":"stop",
                        "message":{"role":"assistant","content":content}}]});
                    lookup::decode(reply.to_string().as_bytes())
                }
                request => {
                    let (body, expect) = request.text()?;
                    note(false, body.to_string());
                    expect.read(&content).or_else(|| nothing(&content))
                }
            }
            .ok_or(INVALID)
        })
    }
}
