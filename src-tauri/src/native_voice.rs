//! Local pause words for a foreground task and a separate audio-only Realtime worker.
//! Both require a pending Duplex request. Neither can answer a card or resume a task.
pub use vayun_realtime as realtime;
#[cfg(windows)]
pub(crate) mod bar;
#[cfg(windows)]
pub(crate) mod cloud;
#[cfg(windows)]
mod desk;
#[cfg(windows)]
mod ear;
#[cfg(windows)]
mod local;
#[cfg(windows)]
mod screen;
#[cfg(test)]
mod tests;
#[cfg(windows)]
mod text;
pub mod transport;
#[cfg(windows)]
mod windows;

use base64::{engine::general_purpose::STANDARD, Engine as _};
use serde_json::{json, Value};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex, MutexGuard};

const FRAME: usize = 640; // Duplex: 320 little-endian i16 samples at 16 kHz
const OFF: &str = "Local pause listening ended.";
const UNAVAILABLE: &str = "Local pause recognition is unavailable. Check the Windows speech models.";
const RESTRICTED: &str = "Local voice needs an active, opted-in foreground task. Realtime voice is unavailable.";
const LOCAL: &str = "Listening for local pause words only. Realtime voice is unavailable.";
const FAILED: &str = "Local pause recognition stopped. Check the microphone and task before continuing.";

type Token = Arc<AtomicBool>;
type Wake = Arc<dyn Fn(Token) + Send + Sync>;

pub(crate) struct Context<'a> {
    /// Trusted local profile and microphone permission, never command data.
    pub(crate) consent: bool,
    pub(crate) private: bool,
    /// Only the active foreground planner, never a Drive or a paused task.
    pub(crate) task: Option<&'a str>,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Outcome {
    Unrelated,
    Consumed,
    Hold,
}

struct Frame([u8; FRAME]);

impl Frame {
    fn parse(msg: &Value) -> Option<Self> {
        let encoded = msg["pcm"].as_str()?;
        if msg["dir"] != "command" || encoded.len() != FRAME.div_ceil(3) * 4 {
            return None;
        }
        // base64 0.21 checks the decoded upper bound before handling padding.
        let mut bytes = [0; FRAME + 2];
        let mut frame = Self([0; FRAME]);
        let valid = STANDARD.decode_slice(encoded, &mut bytes).ok() == Some(FRAME);
        frame.0.copy_from_slice(&bytes[..FRAME]);
        bytes.fill(0);
        valid.then_some(frame)
    }
}

impl Drop for Frame {
    fn drop(&mut self) {
        self.0.fill(0);
    }
}

trait Recognizer {
    /// true can only request a pause, never grant any other authority.
    fn hear(&mut self, frame: &[u8; FRAME]) -> Option<bool>;
}

#[cfg(not(windows))]
fn open(_: &Path) -> Option<Box<dyn Recognizer>> {
    None
}

#[cfg(windows)]
pub(crate) use windows::models_ready;
#[cfg(windows)]
pub(crate) fn vad_ready(bridge: &Path) -> bool {
    cloud::ready(bridge)
}
#[cfg(windows)]
use windows::open;

#[derive(Clone, Copy, PartialEq, Eq)]
enum State {
    Loading,
    Ready,
    Listening,
    Hold,
    Failed,
    Unavailable,
    Revoked,
}

struct Run {
    owner: String,
    token: Token,
    stop: Token,
    state: State,
    frames: Option<mpsc::SyncSender<Frame>>,
}

impl Run {
    fn revoke(&mut self) {
        self.stop.store(true, Ordering::Release);
        self.frames.take();
        self.state = State::Revoked;
    }
}

#[derive(Default)]
struct Link {
    wake: Option<Wake>,
    requested: bool,
    busy: bool,
    run: Option<Run>,
    // Only rotate a token which this exact recognizer interrupted, after the
    // session thread has taken the pause. Never reset an issued flag.
    rotate: Option<Token>,
}

impl Link {
    fn finish(&mut self) -> bool {
        if let Some(mut run) = self.run.take() {
            if matches!(run.state, State::Hold | State::Failed) {
                self.rotate = Some(run.token.clone());
            }
            run.revoke();
            true
        } else {
            false
        }
    }
}

// Explicit provider, remote approvals and screen/audio-sharing options
// must never be reinterpreted as a local microphone request.
fn local_request(msg: &Value) -> bool {
    msg["dir"] == "command"
        && msg["type"] == "set_live_voice"
        && msg["on"] == true
        && msg.as_object().is_some_and(|fields| {
            fields.iter().all(|(key, value)| {
                matches!(key.as_str(), "dir" | "type" | "on") || (key == "voice_sound" && value.is_boolean())
            })
        })
}

/// A separate bounded queue keeps the 50 Hz device stream out of the
/// command mailbox, including while a planner is blocked in I/O.
#[derive(Default, Clone)]
pub(crate) struct Ingress(Arc<Mutex<Link>>);

impl Ingress {
    fn lock(&self) -> MutexGuard<'_, Link> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The wake is an internal mailbox notification, never an input command.
    /// It carries the original cancellation token and no audio or transcript.
    pub(crate) fn session(&self, wake: impl Fn(Token) + Send + Sync + 'static) -> Session {
        self.lock().wake = Some(Arc::new(wake));
        Session {
            ingress: Some(self.clone()),
            attached: false,
        }
    }

    /// Called before the regular backend's token and mailbox processing.
    pub(crate) fn intercept(&self, msg: &Value, token: &mut Token) -> bool {
        let kind = msg["type"].as_str().unwrap_or_default();
        let control = matches!(
            kind,
            "set_live_voice"
                | "voice_device_failed"
                | "private_mode"
                | "input_settings"
                | "set_mode"
                | "start"
                | "drive"
                | "follow_up"
                | "pause"
                | "stop"
        );
        if !control && kind != "voice_pcm" && !token.load(Ordering::Acquire) {
            return false;
        }
        let mut link = self.lock();
        if link.rotate.take().is_some_and(|issued| Arc::ptr_eq(&issued, token)) {
            *token = Token::default();
        }
        if kind == "voice_pcm" {
            if let Some(run) = link.run.as_mut().filter(|run| run.state == State::Listening) {
                if !Arc::ptr_eq(&run.token, token) || token.load(Ordering::Acquire) {
                    run.revoke();
                } else if let Some(tx) = &run.frames {
                    if !Frame::parse(msg).is_some_and(|frame| tx.try_send(frame).is_ok()) {
                        // No gaps in a recognized utterance. Disconnect and
                        // let the worker request a fail-closed pause.
                        run.frames.take();
                    }
                }
            }
            return true;
        }
        if control {
            link.requested = local_request(msg);
            if let Some(run) = &mut link.run {
                // A late off must not undo a pause that has already fired.
                if !matches!(run.state, State::Hold | State::Failed) {
                    run.revoke();
                }
            }
        }
        false
    }

    /// Release the wake sender before the main command sender is dropped.
    pub(crate) fn shutdown(&self) {
        let mut link = self.lock();
        link.requested = false;
        link.wake.take();
        link.finish();
    }

    fn notification(&self, stop: &Token, state: State) -> Option<(Wake, Token)> {
        let mut link = self.lock();
        let wake = link.wake.clone()?;
        let run = link.run.as_mut()?;
        if !Arc::ptr_eq(stop, &run.stop) || stop.load(Ordering::Acquire) {
            return None;
        }
        // Interrupt the model/driver before freeing large recognizer objects.
        // A token already revoked by the user must never be renewed by us.
        if matches!(state, State::Hold | State::Failed)
            && run
                .token
                .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                .is_err()
        {
            return None;
        }
        run.state = state;
        Some((wake, run.token.clone()))
    }

    fn listen(
        &self,
        stop: &Token,
        receiver: mpsc::Receiver<Frame>,
        create: impl FnOnce() -> Option<Box<dyn Recognizer>>,
    ) {
        let mut loaded = false;
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            if stop.load(Ordering::Acquire) {
                return None;
            }
            let Some(mut recognizer) = create() else {
                return self.notification(stop, State::Unavailable);
            };
            let (wake, token) = self.notification(stop, State::Ready)?;
            loaded = true;
            // Never hold the ingress or device lock while waiting for the
            // main command queue. The recognizer lives on this thread only.
            wake(token);
            // Duplex sends a frame every 20 ms, even in silence. A
            // disconnected device must not retain a recognizer indefinitely.
            while let Ok(frame) = receiver.recv_timeout(std::time::Duration::from_secs(10)) {
                if stop.load(Ordering::Acquire) {
                    return None;
                }
                match recognizer.hear(&frame.0) {
                    Some(false) => {}
                    Some(true) => return self.notification(stop, State::Hold),
                    None => break,
                }
            }
            self.notification(stop, State::Failed)
        }));
        let notify =
            result.unwrap_or_else(|_| self.notification(stop, if loaded { State::Failed } else { State::Unavailable }));
        self.lock().busy = false;
        if let Some((wake, token)) = notify {
            wake(token);
        }
    }
}

#[derive(Default)]
pub(crate) struct Session {
    ingress: Option<Ingress>,
    attached: bool,
}

fn status(emit: &impl Fn(String), on: bool, reason: &str) {
    emit(crate::mcp_native::scrub::line(json!({
        "dir":"event", "type":"live_voice", "on":on,
        "connected":false, "spent_usd":0.0, "reason":reason,
    })));
}

impl Session {
    pub(crate) fn active(&self) -> bool {
        self.attached
    }

    fn start(
        &self,
        task: &str,
        token: &Token,
        create: impl FnOnce() -> Option<Box<dyn Recognizer>> + Send + 'static,
    ) -> bool {
        let Some(channel) = &self.ingress else { return false };
        let (tx, rx) = mpsc::sync_channel(12);
        let stop = Token::default();
        {
            let mut link = channel.lock();
            if !std::mem::take(&mut link.requested) || link.busy || link.wake.is_none() || token.load(Ordering::Acquire)
            {
                return false;
            }
            link.busy = true;
            link.run = Some(Run {
                owner: task.to_owned(),
                token: token.clone(),
                stop: stop.clone(),
                state: State::Loading,
                frames: Some(tx),
            });
        }
        let ingress = channel.clone();
        if std::thread::Builder::new()
            .name("vayun-pause-words".into())
            .spawn(move || ingress.listen(&stop, rx, create))
            .is_err()
        {
            let mut link = channel.lock();
            link.busy = false;
            link.finish();
            return false;
        }
        true
    }

    /// Called on every engine command, including internal null wake-ups.
    /// The engine rechecks the same active task before applying Hold.
    pub(crate) fn handle(
        &mut self,
        msg: &Value,
        bridge: &Path,
        context: Context<'_>,
        cancelled: &Token,
        emit: &impl Fn(String),
    ) -> Outcome {
        let kind = msg["type"].as_str().unwrap_or_default();
        let voice = matches!(kind, "voice_device_failed" | "set_live_voice" | "voice_pcm") || msg.is_null();
        let otherwise = if voice { Outcome::Consumed } else { Outcome::Unrelated };
        if !self.active() && kind != "set_live_voice" {
            return otherwise;
        }
        let Some(channel) = &self.ingress else {
            status(emit, false, if msg["on"] == false { "" } else { RESTRICTED });
            return otherwise;
        };
        let task = context
            .task
            .filter(|id| context.consent && !context.private && !id.is_empty() && id.len() <= 256);
        let mut link = channel.lock();
        if kind == "set_live_voice" && !self.attached {
            let Some(task) = task.filter(|_| local_request(msg)) else {
                link.requested = false;
                drop(link);
                status(emit, false, if msg["on"] == false { "" } else { RESTRICTED });
                return Outcome::Consumed;
            };
            drop(link);
            let path = bridge.to_owned();
            self.attached = self.start(task, cancelled, move || open(&path));
            if !self.attached {
                status(emit, false, UNAVAILABLE);
            }
            return Outcome::Consumed;
        }
        let Some(run) = link.run.as_mut() else {
            self.attached = false;
            return otherwise;
        };
        if msg.is_null() && !Arc::ptr_eq(&run.token, cancelled) {
            return Outcome::Consumed; // delayed wake from a previous owner
        }
        let owner = task == Some(run.owner.as_str()) && Arc::ptr_eq(&run.token, cancelled);
        let control = matches!(
            kind,
            "private_mode" | "input_settings" | "set_mode" | "start" | "drive" | "follow_up" | "pause" | "stop"
        );
        // Do not let a late mic-off or answer overtake a published pause.
        // Global revocations and the person's own task controls still win.
        let hold = owner && !control && matches!(run.state, State::Hold | State::Failed);
        let revoke = !owner
            || control
            || matches!(kind, "voice_device_failed" | "set_live_voice")
            || run.state == State::Revoked;
        if revoke && !hold {
            self.attached = false;
            link.finish();
            drop(link);
            status(emit, false, if kind == "voice_device_failed" { FAILED } else { OFF });
            return otherwise;
        }
        if !msg.is_null() && !hold {
            return otherwise;
        }
        match run.state {
            State::Ready if !cancelled.load(Ordering::Acquire) => {
                run.state = State::Listening;
                drop(link);
                status(emit, true, LOCAL);
                emit(json!({"dir":"event","type":"voice_ready"}).to_string());
                Outcome::Consumed
            }
            State::Loading | State::Listening => Outcome::Consumed,
            state => {
                self.attached = false;
                link.finish();
                drop(link);
                let (reason, outcome) = match state {
                    State::Hold => ("Local pause word heard.", Outcome::Hold),
                    State::Failed => (FAILED, Outcome::Hold),
                    _ => (UNAVAILABLE, Outcome::Consumed),
                };
                status(emit, false, reason);
                outcome
            }
        }
    }

    pub(crate) fn close(&mut self, emit: &impl Fn(String)) {
        if std::mem::take(&mut self.attached) && self.ingress.as_ref().is_some_and(|channel| channel.lock().finish()) {
            status(emit, false, OFF);
        }
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        if let Some(ingress) = &self.ingress {
            ingress.shutdown();
        }
    }
}
