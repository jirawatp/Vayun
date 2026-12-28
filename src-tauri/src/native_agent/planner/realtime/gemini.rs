//! One approved proposal of Gemini Live, in a session of its own.
//!
//! Its replies are speech, never text. So the answer comes as the one argument
//! of a function that does nothing here. Speech is dropped unheard, and a reply
//! without that call is refused. No microphone or tool result is sent, and no
//! picture but the one that the request brings.
use super::*;
use crate::realtime::{
    connection::{parse_message, Service, MAX_FRAME as MAX_SPEECH},
    voice::gemini::{cost_usd, MODEL},
};
use serde_json::{json, Value};

const ANSWER: &str = "answer";
/// The rules before it say to use no tools. This function is only the way the answer comes back.
const CALL: &str = "\nNever speak. Return that one JSON object by calling the function answer exactly once, with the object as its string json. The function runs nothing and is the only one there is.";
/// A bound on what a server may send before the session is ready, and for one reply.
const SETUP_MESSAGES: usize = 64;
const REPLY_MESSAGES: usize = 4096;
/// The bill can come after the call. The reply does not wait longer for it.
const SETTLE: Duration = Duration::from_secs(3);
/// What a request costs when the server never says. The voice route books the same for a reply.
const UNREPORTED_USD: f64 = 0.05;

fn setup(instructions: &str) -> String {
    json!({"setup": {
        "model": format!("models/{MODEL}"),
        "generationConfig": {"responseModalities":["AUDIO"], "thinkingConfig":{"thinkingLevel":"minimal"}},
        "systemInstruction": {"parts":[{"text": format!("{instructions}{CALL}")}]},
        "tools": [{"functionDeclarations":[{
            "name": ANSWER,
            "description": "Gives the answer to the request. It runs nothing.",
            "parametersJsonSchema": {
                "type":"object",
                "properties":{"json":{"type":"string","description":"The one JSON object, as text."}},
                "required":["json"]
            }
        }]}],
        "realtimeInputConfig": {"automaticActivityDetection":{"disabled":true}},
    }})
    .to_string()
}

/// The next whole message, or None when the wait ended first.
fn receive(link: &mut impl Transport, window: Window<'_>, until: Instant) -> Result<Option<Value>, &'static str> {
    loop {
        window.check()?;
        let now = Instant::now();
        if now >= until {
            return Ok(None);
        }
        // Short waits, so that Pause, Stop and the person's own input are seen at once.
        let step = until.min(now + Duration::from_millis(100));
        if let Some(text) = link.recv(step).map_err(|_| UNAVAILABLE)? {
            let message = parse_message(&text, MAX_SPEECH).map_err(|_| INVALID)?;
            if message.get("error").is_some() {
                return Err(UNAVAILABLE);
            }
            return Ok(Some(message));
        }
    }
}

/// The text of the one call allowed, or a refusal. Another name, a second call or more fields are not an answer.
fn answer(message: &Value, found: &mut Option<String>) -> Result<(), &'static str> {
    if message.get("toolCallCancellation").is_some() || message["serverContent"]["interrupted"] == true {
        return Err(INVALID);
    }
    let Some(call) = message.get("toolCall") else {
        return Ok(());
    };
    let [call] = call["functionCalls"].as_array().ok_or(INVALID)?.as_slice() else {
        return Err(INVALID);
    };
    let args = call["args"].as_object().ok_or(INVALID)?;
    let text = args.get("json").and_then(Value::as_str).ok_or(INVALID)?;
    if found.is_some() || call["name"] != ANSWER || args.len() != 1 || text.len() > MAX_FRAME {
        return Err(INVALID);
    }
    *found = Some(text.to_owned());
    Ok(())
}

fn reply(link: &mut impl Transport, window: Window<'_>, budget: &mut Budget) -> Result<String, &'static str> {
    let (mut found, mut until, mut billed) = (None, window.until, false);
    let result = (|| {
        for _ in 0..REPLY_MESSAGES {
            let Some(message) = receive(link, window, until)? else {
                return if found.is_some() { Ok(()) } else { Err(window.late) };
            };
            // A bill counts even in the message that ends the task.
            let usd = cost_usd(&message["usageMetadata"]);
            if usd > 0.0 {
                billed = true;
                budget.charge(usd);
            }
            let known = found.is_some();
            answer(&message, &mut found)?;
            if message["serverContent"]["turnComplete"] == true {
                return Ok(());
            }
            if found.is_some() && !known {
                until = until.min(Instant::now() + SETTLE);
            }
        }
        Err(INVALID)
    })();
    if !billed {
        budget.charge(UNREPORTED_USD);
    }
    result?;
    found.ok_or(INVALID)
}

pub(super) fn exchange(
    body: Request,
    window: Window<'_>,
    socket: impl Transport,
    budget: &mut Budget,
    protected: &str,
) -> Result<Turn, &'static str> {
    if budget.exhausted() {
        return Err(CAPPED);
    }
    window.check()?;
    let (body, expect, picture) = pictures::realtime(body, window.stop)?;
    let instructions = body["messages"][0]["content"].as_str().ok_or(INVALID)?;
    let text = body["messages"][1]["content"].as_str().ok_or(INVALID)?;
    if body["model"] != MODEL || socket.endpoint().service() != Service::Gemini {
        return Err(INVALID);
    }
    if instructions.contains(protected) || text.contains(protected) {
        return Err(cloud::KEY_IN_TASK);
    }
    let mut link = Bound(window, socket);
    let send = |link: &mut Bound<_>, wire: &str| link.send(wire, window.until).map_err(|_| UNAVAILABLE);
    let result = (|| {
        send(&mut link, &setup(instructions))?;
        let mut ready = false;
        for _ in 0..SETUP_MESSAGES {
            let message = receive(&mut link, window, window.until)?.ok_or(window.late)?;
            if message["setupComplete"].is_object() {
                ready = true;
                break;
            }
        }
        if !ready {
            return Err(UNAVAILABLE);
        }
        // The task leaves this PC only now. It goes as one typed turn, the way live_gemini.py says a text.
        let shown = picture.as_ref().map(|picture| {
            // Every PNG starts with the same bytes, and base64 shows them.
            let png = picture.starts_with("iVBORw0KGgo");
            let mime = if png { "image/png" } else { "image/jpeg" };
            json!({"video":{"data":picture,"mimeType":mime}})
        });
        let inputs = [json!({"activityStart":{}}), json!({"text":text})];
        for input in inputs.into_iter().chain(shown).chain([json!({"activityEnd":{}})]) {
            let sent = window
                .check()
                .and_then(|()| send(&mut link, &json!({"realtimeInput":input}).to_string()));
            if sent.is_err() && input.get("activityStart").is_none() {
                // The text went out, or may have, and nobody will read its bill.
                budget.charge(UNREPORTED_USD);
            }
            sent?;
        }
        reply(&mut link, window, budget)
    })();
    link.close();
    window.check()?;
    // The same parser and key check as for every hosted answer. The engine still asks before each step.
    cloud::protected_turn(&result?, Some(protected), &expect)
}

#[cfg(test)]
mod tests;
