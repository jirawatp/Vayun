//! Cloud voice audio never travels through a webview or a remote client.
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Condvar, Mutex};

use super::frames::{Frame, FrameSink};
use base64::{engine::general_purpose::STANDARD, Engine};

pub(crate) type SendLine = Arc<dyn Fn(&str) + Send + Sync>;
/// The line that tells the worker the microphone or speaker stopped: the device's own reason, and whether it was
/// the microphone permission (only then does the panel point to System Settings).
fn failed(reason: &str) -> String {
    let reason: String = reason.chars().take(300).collect();
    let mut line = serde_json::json!({"dir": "command", "type": "voice_device_failed", "reason": reason});
    if reason == super::DENIED_MIC {
        line["denied"] = true.into();
    }
    line.to_string()
}

#[derive(Default)]
pub(crate) struct Duplex {
    #[cfg(test)]
    test_device: Mutex<Option<Device>>,
    requested: AtomicBool,
    active: Mutex<Option<Stream>>,
}

#[derive(Default)]
struct Stream {
    stopped: Arc<AtomicBool>,
    generation: Arc<AtomicU64>,
    speaker: Output,
}

type Packet = (u64, Vec<u8>);
pub(super) type Output = Arc<Playback>;
const MAX_PACKETS: usize = 32;

/// The worker never waits for space. The player releases the lock before waiting or scheduling audio.
#[derive(Default)]
pub(super) struct Playback {
    queue: Mutex<VecDeque<Packet>>,
    ready: Condvar,
}

impl Playback {
    fn clear(&self) {
        self.queue.lock().unwrap().clear();
        self.ready.notify_one();
    }

    fn push(&self, packet: Packet) {
        let mut queue = self.queue.lock().unwrap();
        if queue.len() < MAX_PACKETS {
            queue.push_back(packet);
            self.ready.notify_one();
        }
    }

    #[cfg(any(test, target_os = "macos", windows))]
    pub(super) fn recv_timeout(&self, timeout: std::time::Duration) -> Option<Packet> {
        let mut queue = self.queue.lock().unwrap();
        if queue.is_empty() && !timeout.is_zero() {
            // A cut may wake us without a packet so the player can stop immediately.
            queue = self.ready.wait_timeout(queue, timeout).unwrap().0;
        }
        queue.pop_front()
    }

    #[cfg(all(test, any(feature = "qa-shell", not(feature = "qa-agent"))))]
    fn try_recv(&self) -> Result<Packet, mpsc::TryRecvError> {
        self.recv_timeout(std::time::Duration::ZERO)
            .ok_or(mpsc::TryRecvError::Empty)
    }
}

impl Drop for Stream {
    fn drop(&mut self) {
        self.stopped.store(true, Ordering::Release);
        self.speaker.clear();
    }
}

/// What stands around the base64 of 20 ms of PCM16 in the microphone's line.
pub(crate) const PCM_LINE: (&str, &str) = (r#"{"dir":"command","type":"voice_pcm","pcm":""#, r#""}"#);

fn encode(frame: &Frame) -> String {
    let mut pcm = Vec::with_capacity(frame.samples.len() * 2);
    for sample in &frame.samples {
        pcm.extend_from_slice(&((*sample * 32768.0) as i16).to_le_bytes());
    }
    let (before, after) = PCM_LINE;
    let mut line = String::with_capacity(before.len() + pcm.len().div_ceil(3) * 4 + after.len());
    line.push_str(before);
    STANDARD.encode_string(&pcm, &mut line);
    line.push_str(after);
    line
}

impl Duplex {
    /// A pending request becomes a stream under this same lock in voice_ready.
    /// An initial voice-off greeting can precede the reply to the request.
    pub(crate) fn requested_or_active(&self) -> bool {
        let active = self.active.lock().unwrap();
        active.is_some() || self.requested.load(Ordering::Acquire)
    }

    pub fn request(&self) {
        self.requested.store(true, Ordering::Release);
    }

    /// Every later request gets a device that hears and plays nothing.
    #[cfg(all(test, windows, any(feature = "qa-agent", not(feature = "qa-shell"))))]
    pub(crate) fn be_silent(&self) {
        let silent: Device = |_, _, _, stopped, _| {
            while !stopped.load(Ordering::Acquire) {
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
            Ok(())
        };
        *self.test_device.lock().unwrap() = Some(silent);
    }

    pub fn stop(&self) -> bool {
        let pending = self.requested.swap(false, Ordering::AcqRel);
        self.stop_device() || pending
    }

    pub fn stop_device(&self) -> bool {
        self.active.lock().unwrap().take().is_some()
    }

    fn cut(active: &Option<Stream>) {
        if let Some(stream) = active.as_ref() {
            // Invalidate audio already in the player's hands, and reclaim every queued slot before the next reply.
            stream.generation.fetch_add(1, Ordering::AcqRel);
            stream.speaker.clear();
        }
    }

    #[cfg(all(test, any(feature = "qa-shell", not(feature = "qa-agent"))))]
    pub fn receive(&self, line: &str, send: SendLine) -> bool {
        self.receive_current(line, send, &|| true)
    }

    pub(crate) fn receive_current(&self, line: &str, send: SendLine, current: &dyn Fn() -> bool) -> bool {
        if !line.contains("voice_") && !line.contains("live_voice") && self.active.lock().unwrap().is_none() {
            return false;
        }
        let Ok(value) = serde_json::from_str::<serde_json::Value>(line) else {
            return false;
        };
        // Replacement invalidates the owner before taking this same lock.
        // An old callback cannot consume the new microphone request, cut
        // a newer reply or put old audio in the replacement's speaker.
        let mut active = self.active.lock().unwrap();
        if !current() {
            return true;
        }
        match value["type"].as_str() {
            Some("live_voice") => {
                if value["on"] != true {
                    active.take();
                    if !value["reason"].as_str().unwrap_or_default().is_empty() {
                        self.requested.store(false, Ordering::Release);
                    }
                }
                false
            }
            Some("voice_ready") => {
                if active.is_none() && self.requested.swap(false, Ordering::AcqRel) {
                    #[cfg(test)]
                    let device = self.test_device.lock().unwrap().unwrap_or(unavailable);
                    #[cfg(all(not(test), target_os = "macos"))]
                    let device = super::macos::duplex;
                    #[cfg(all(not(test), windows))]
                    let device = super::windows::duplex;
                    #[cfg(all(not(test), not(target_os = "macos"), not(windows)))]
                    let device = unavailable;
                    *active = Some(Stream::start(send, device));
                }
                true
            }
            Some("stopped" | "failed" | "done") => {
                Self::cut(&active);
                false
            }
            Some("voice_cut") => {
                Self::cut(&active);
                true
            }
            Some("voice_audio") => {
                if let Some(stream) = active.as_ref() {
                    let seq = stream.generation.load(Ordering::Acquire);
                    if let Some(data) = value["pcm"].as_str().filter(|s| s.len() <= 12800) {
                        if let Ok(bytes) = STANDARD.decode(data) {
                            if !bytes.is_empty() && bytes.len() % 2 == 0 {
                                stream.speaker.push((seq, bytes));
                            }
                        }
                    }
                }
                true
            }
            _ => false,
        }
    }
}

type Device = fn(FrameSink, Output, &AtomicU64, &AtomicBool, &AtomicBool) -> Result<(), String>;

#[cfg(any(test, not(any(target_os = "macos", windows))))]
fn unavailable(_: FrameSink, _: Output, _: &AtomicU64, _: &AtomicBool, _: &AtomicBool) -> Result<(), String> {
    Err("Audio unavailable".into())
}

impl Stream {
    fn start(send: SendLine, device: Device) -> Self {
        let stream = Self::default();
        let stopped = stream.stopped.clone();
        let generation = stream.generation.clone();
        let rx = stream.speaker.clone();
        std::thread::spawn(move || {
            // Neither the real-time tap nor the playback loop can block on a worker that does not read.
            let (tx, frames) = mpsc::sync_channel::<Frame>(25);
            let overflow = Arc::new(AtomicBool::new(false));
            let full = overflow.clone();
            let sink: FrameSink = Arc::new(move |frame| {
                if tx.try_send(frame.clone()).is_err() {
                    full.store(true, Ordering::Release);
                }
            });
            let done = stopped.clone();
            let writer = send.clone();
            std::thread::spawn(move || {
                while let Ok(frame) = frames.recv() {
                    if done.load(Ordering::Acquire) {
                        break;
                    }
                    writer(&encode(&frame));
                }
            });
            if let Err(reason) = device(sink, rx, &generation, &stopped, &overflow) {
                if !stopped.swap(true, Ordering::AcqRel) {
                    send(&failed(&reason));
                }
            }
        });
        stream
    }
}

#[cfg(all(test, any(feature = "qa-shell", not(feature = "qa-agent"))))]
mod tests {
    use super::*;
    use std::time::Duration;

    const ON: &str = r#"{"dir":"event","type":"voice_ready"}"#;
    const OFF: &str = r#"{"dir":"event","type":"live_voice","on":false}"#;
    const AUDIO: &str = r#"{"dir":"event","type":"voice_audio","pcm":"AQA="}"#;

    #[test]
    fn a_retired_session_cannot_consume_or_revoke_a_new_device_request() {
        let device = Duplex::default();
        let send: SendLine = Arc::new(|_| panic!("retired callback started the device"));
        device.request();
        for event in [ON, r#"{"type":"live_voice","on":false,"reason":"old"}"#] {
            assert!(device.receive_current(event, send.clone(), &|| false));
            assert!(device.requested.load(Ordering::Acquire));
            assert!(device.active.lock().unwrap().is_none());
        }
        *device.active.lock().unwrap() = Some(Stream::default());
        for event in [AUDIO, OFF, r#"{"type":"voice_cut"}"#] {
            assert!(device.receive_current(event, send.clone(), &|| false));
        }
        let active = device.active.lock().unwrap();
        let stream = active.as_ref().unwrap();
        assert_eq!(stream.generation.load(Ordering::Acquire), 0);
    }

    #[test]
    fn voice_snapshot_tracks_a_pending_request_a_fake_stream_and_revocation() {
        let device = Duplex::default();
        let send: SendLine = Arc::new(|_| panic!("no device or audio expected"));
        assert!(!device.requested_or_active());
        device.request();
        device.receive(OFF, send.clone()); // A new worker's greeting preserves the pending switch.
        assert!(device.requested_or_active());
        {
            // Simulate voice_ready's handover without starting capture or playback threads.
            let mut active = device.active.lock().unwrap();
            assert!(device.requested.swap(false, Ordering::AcqRel));
            *active = Some(Stream::default());
        }
        assert!(device.requested_or_active());
        device.receive(OFF, send.clone());
        assert!(!device.requested_or_active());
        device.request();
        device.receive(r#"{"type":"live_voice","on":false,"reason":"declined"}"#, send);
        assert!(!device.requested_or_active());
        device.request();
        assert!(device.stop());
        assert!(!device.requested_or_active());
    }

    #[test]
    fn permission_failure_requires_a_fresh_request_and_never_opens_a_real_device() {
        let device = Duplex::default();
        let (tx, rx) = mpsc::channel();
        let send: SendLine = Arc::new(move |line| tx.send(line.to_owned()).unwrap());
        device.receive(ON, send.clone());
        assert!(device.active.lock().unwrap().is_none());
        for _ in 0..2 {
            device.request();
            device.receive(ON, send.clone());
            let line = rx.recv_timeout(Duration::from_secs(2)).unwrap();
            let value: serde_json::Value = serde_json::from_str(&line).unwrap();
            assert_eq!(value["type"], "voice_device_failed");
            assert_eq!(value["reason"], "Audio unavailable");
            assert!(value.get("denied").is_none());
            device.receive(OFF, send.clone());
            assert!(device.receive(AUDIO, send.clone()));
            assert!(device.active.lock().unwrap().is_none());
        }
    }

    #[test]
    fn a_frame_is_one_strict_line_of_16_bit_samples_at_full_scale() {
        let samples = vec![0.0, 0.5, -0.5, 1.0, -1.0, 2.0, 1.0 / 32768.0];
        let line = encode(&Frame { samples, t_ns: 7 });
        let value: serde_json::Value = serde_json::from_str(&line).unwrap();
        assert_eq!(
            (&value["dir"], &value["type"]),
            (&"command".into(), &"voice_pcm".into())
        );
        assert_eq!(value.as_object().unwrap().len(), 3);
        let pcm = STANDARD.decode(value["pcm"].as_str().unwrap()).unwrap();
        let heard: Vec<_> = pcm
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| i16::from_le_bytes(*pair))
            .collect();
        assert_eq!(heard, [0, 16384, -16384, i16::MAX, i16::MIN, i16::MAX, 1]);
        assert_eq!(line.capacity(), line.len(), "written in one piece");
    }

    #[test]
    fn only_the_microphone_permission_is_reported_as_denied() {
        let denied: serde_json::Value = serde_json::from_str(&failed(super::super::DENIED_MIC)).unwrap();
        assert_eq!(denied["denied"], true);
        let engine: serde_json::Value =
            serde_json::from_str(&failed("Echo cancellation could not start. error -10875")).unwrap();
        assert!(engine.get("denied").is_none() && engine["reason"].as_str().unwrap().contains("-10875"));
        assert_eq!(failed(&"x".repeat(400)).matches('x').count(), 300);
    }

    #[test]
    fn closing_before_ready_revokes_even_a_late_permission_request() {
        let device = Duplex::default();
        device.request();
        assert!(device.stop());
        assert!(device.receive(ON, Arc::new(|_| panic!("revoked"))));
        assert!(device.active.lock().unwrap().is_none());
    }

    #[test]
    fn cut_makes_room_for_the_first_packet_of_a_new_reply() {
        let device = Duplex::default();
        let stream = Stream::default();
        let rx = stream.speaker.clone();
        let generation = stream.generation.clone();
        *device.active.lock().unwrap() = Some(stream);
        let send: SendLine = Arc::new(|_| panic!("unexpected input"));
        // A slow player has not consumed anything when the next reply arrives.
        for _ in 0..=MAX_PACKETS {
            assert!(device.receive(AUDIO, send.clone()));
        }
        assert_eq!(rx.queue.lock().unwrap().len(), MAX_PACKETS);
        assert!(device.receive(r#"{"type":"voice_cut"}"#, send.clone()));
        assert!(device.receive(r#"{"type":"voice_audio","pcm":"AgA="}"#, send.clone()));
        assert!(device.receive(r#"{"type":"voice_audio","pcm":"AwA="}"#, send));
        let current = generation.load(Ordering::Acquire);
        assert_eq!(rx.recv_timeout(Duration::from_millis(5)), Some((current, vec![2, 0])));
        assert_eq!(rx.try_recv().unwrap(), (current, vec![3, 0]));
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn audio_stays_native_and_cut_invalidates_queued_samples() {
        let device = Duplex::default();
        let stream = Stream::default();
        let rx = stream.speaker.clone();
        let generation = stream.generation.clone();
        let stopped = stream.stopped.clone();
        *device.active.lock().unwrap() = Some(stream);
        let send: SendLine = Arc::new(|_| panic!("unexpected input"));
        assert!(device.receive(AUDIO, send.clone()));
        // The player can already have taken a packet out of the queue when the cut arrives.
        let (seq, data) = rx.try_recv().unwrap();
        assert!(device.receive(AUDIO, send.clone()));
        assert!(device.receive(r#"{"type":"voice_cut"}"#, send.clone()));
        assert_ne!(seq, generation.load(Ordering::Acquire));
        assert_eq!(data, [1, 0]);
        assert!(rx.try_recv().is_err());
        assert!(device.receive(AUDIO, send.clone()));
        device.stop();
        assert!(stopped.load(Ordering::Acquire));
        assert!(device.receive(AUDIO, send));
        assert!(rx.try_recv().is_err());
    }

    #[cfg(target_os = "macos")]
    mod replay {
        include!(concat!(env!("CARGO_MANIFEST_DIR"), "/../qa/replay/duplex_native.rs"));
    }
}
