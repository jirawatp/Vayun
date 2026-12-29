//! Private MCP form requests. A task id and a broadcast confirmation never suffice to answer.
//! The app holds one challenge on the originating socket until the user answers or the route changes.

use super::{new_token, Client, RemoteHub, Reply};
use serde_json::{json, Value};
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{Duration, Instant};

const WAIT: Duration = Duration::from_secs(50);

pub(super) fn call_of(value: &Value) -> Option<String> {
    if !matches!(value["type"].as_str(), Some("run_task" | "step" | "plan_step")) {
        return None;
    }
    let call = value["form_call"].as_str()?;
    (call.len() == 32 && call.bytes().all(|b| b.is_ascii_hexdigit())).then(|| call.to_string())
}

pub(super) struct Pending {
    task: String,
    id: String,
    call: String,
    challenge: String,
    answer: Option<Sender<&'static str>>,
}

impl Client {
    pub(super) fn receive_form(&self, value: &Value) {
        let mut slot = self.form.lock().unwrap();
        let Some(p) = slot.as_mut() else { return };
        if value["challenge"] != p.challenge
            || value["task"] != p.task
            || value["id"] != p.id
            || value["form_call"] != p.call
        {
            return;
        }
        let decision = match value["decision"].as_str() {
            Some("allow") => "allow",
            Some("skip") => "skip",
            Some("local") => "local",
            _ => return,
        };
        if let Some(sender) = p.answer.take() {
            let _ = sender.send(decision);
        }
    }
}

/// Never retain the socket while the person decides. EOF drops the sender immediately.
pub(crate) struct Form {
    origin: Reply,
    request: Value,
    receiver: Receiver<&'static str>,
    deadline: Instant,
}

// Check the local-only marker before resolving a socket or allocating a
// challenge. A plan prompt may describe a locally resolved OCR row and point.
fn client_question(event: &Value) -> Option<(&str, &str)> {
    let id = event["id"].as_str()?;
    let question = event["question"].as_str()?;
    if id.starts_with("native-private-")
        || question.trim().is_empty()
        || question.len() > 4096
        || !event["allow"].is_string()
    {
        return None;
    }
    Some((id, question))
}

impl RemoteHub {
    /// A task id in a status broadcast is not a capability to drive or finish that task.
    pub(crate) fn owns_task(&self, task: &str, sender: &Reply) -> bool {
        self.owner
            .lock()
            .unwrap()
            .as_ref()
            .is_some_and(|(id, origin)| id == task && origin.0.ptr_eq(&sender.0))
    }

    pub(crate) fn started_by(&self, task: &str, origin: Option<&Reply>) {
        self.started(task, origin.is_some());
        *self.owner.lock().unwrap() = origin.map(|reply| (task.into(), reply.clone()));
    }

    pub(crate) fn cancel_form(&self) {
        if let Some((_, owner)) = self.owner.lock().unwrap().as_ref() {
            if let Some(client) = owner.0.upgrade() {
                client.form.lock().unwrap().take();
            }
        }
    }

    /// Only plain questions. New display requirements must remain local until explicitly supported.
    pub(crate) fn form(&self, event: &Value, step: impl FnOnce(&str) -> Option<Reply>) -> Option<Form> {
        if event["dir"] != "event"
            || event["type"] != "confirm"
            || event.as_object()?.keys().any(|key| {
                !matches!(
                    key.as_str(),
                    // `called` stays here: the panel shows it beside the question.
                    "dir" | "type" | "task" | "id" | "question" | "allow" | "step_id" | "called"
                )
            })
        {
            return None;
        }
        let task = event["task"].as_str()?;
        let (id, question) = client_question(event)?;
        let owner = self.owner.lock().unwrap();
        let (current, starter) = owner.as_ref()?;
        if current != task {
            return None;
        }
        let origin = match event.get("step_id") {
            Some(step_id) => step(step_id.as_str()?)?,
            None => starter.clone(),
        };
        if !origin.0.ptr_eq(&starter.0) {
            return None;
        }
        let call = origin.1.clone()?;
        let client = origin.0.upgrade()?;
        let challenge = new_token();
        let request = json!({"type":"ask_form","id":id,"task":task,"form_call":call,
            "challenge":challenge,"question":question});
        let (tx, receiver) = mpsc::channel();
        *client.form.lock().unwrap() = Some(Pending {
            task: task.into(),
            id: id.into(),
            call,
            challenge,
            answer: Some(tx),
        });
        Some(Form {
            origin,
            request,
            receiver,
            deadline: Instant::now() + WAIT,
        })
    }
}

#[cfg(any(feature = "qa-shell", not(feature = "qa-agent")))]
#[test]
fn local_plan_questions_do_not_reach_the_owners_form_or_status() {
    let mut event = json!({"dir":"event","type":"confirm","task":"t",
        "id":"native-private-one","question":"OCR #5 at (8, 2)","allow":"Allow"});
    assert!(client_question(&event).is_none());
    assert_eq!(
        super::remote_event(&event.to_string(), |_| true),
        Some(json!({"dir":"event","type":"confirm","task":"t"}))
    );
    // The panel's own review is no reason to keep a question from the client.
    event["id"] = json!("native-visual-one");
    assert!(client_question(&event).is_some());
    event["id"] = json!("native-one");
    event["question"] = json!("Continue?");
    assert_eq!(client_question(&event), Some(("native-one", "Continue?")));
}

impl Form {
    /// Run on a worker. The reader must continue to process stops, status and disconnects.
    pub(crate) fn wait(&self) -> &'static str {
        let sent = self.origin.0.upgrade().is_some_and(|client| {
            let current = client
                .form
                .lock()
                .unwrap()
                .as_ref()
                .is_some_and(|p| self.request["challenge"] == p.challenge);
            current && client.send(&self.request.to_string())
        });
        if sent {
            if let Ok(decision) = self
                .receiver
                .recv_timeout(self.deadline.saturating_duration_since(Instant::now()))
            {
                return decision;
            }
            self.origin
                .send(&json!({"type":"cancel_form","challenge":self.request["challenge"]}).to_string());
        }
        "local"
    }

    /// Recheck the slot at delivery. Revocation wins even over an answer waiting on the UI thread.
    pub(crate) fn finish(self, decision: &str, enabled: bool) -> String {
        let current = self.origin.0.upgrade().is_some_and(|client| {
            client
                .form
                .lock()
                .unwrap()
                .take_if(|p| self.request["challenge"] == p.challenge)
                .is_some()
        });
        let result = if current && enabled && Instant::now() < self.deadline {
            decision
        } else {
            "local"
        };
        json!({"dir":"event","type":"client_answer","task":self.request["task"],
            "id":self.request["id"],"decision":result})
        .to_string()
    }
}
