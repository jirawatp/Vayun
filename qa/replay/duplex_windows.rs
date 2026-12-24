// Only compiled in the Rust test binary on Windows. The real Windows device (`voice::windows::duplex`) runs against
// the real bridge process and live Qwen. With VAYUN_VOICE_WAV set, the recording takes the microphone's place
// (the device's development path); without it, the device opens the real default endpoints.
//
//   VAYUN_QA_BRIDGE_PYTHON  the bridge's interpreter (default bridge\.venv\Scripts\python.exe)
//   Qwen settings come from the environment, as for the app (a relay through the Mac in QA; never a key here).
use super::*;
use crate::backend::{AgentBackend, Invocation, ProcessBackend};
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::time::Instant;

static FRAMES: AtomicU64 = AtomicU64::new(0);
/// Set once reply audio is arriving: the device's next frames carry VAYUN_QA_BARGE_WAV in place of the
/// recording, so the person speaks over the reply whenever it comes.
static BARGE: AtomicBool = AtomicBool::new(false);

fn counted(
    sink: FrameSink,
    output: Output,
    generation: &AtomicU64,
    stopped: &AtomicBool,
    overflow: &AtomicBool,
) -> Result<(), String> {
    use crate::voice::frames::{read_wav, Framer};
    let over: Vec<Frame> = std::env::var_os("VAYUN_QA_BARGE_WAV")
        .map(|path| {
            let wav = read_wav(&std::fs::read(path).unwrap()).unwrap();
            Framer::new(wav.rate as f64).push(&wav.samples, 0)
        })
        .unwrap_or_default();
    let said = std::sync::atomic::AtomicUsize::new(0);
    let counting: FrameSink = Arc::new(move |frame| {
        FRAMES.fetch_add(1, Ordering::Relaxed);
        if BARGE.load(Ordering::Acquire) {
            if let Some(piece) = over.get(said.fetch_add(1, Ordering::Relaxed)) {
                return sink(&Frame {
                    samples: piece.samples.clone(),
                    t_ns: frame.t_ns,
                });
            }
        }
        sink(frame)
    });
    crate::voice::windows::duplex(counting, output, generation, stopped, overflow)
}

struct Bridge {
    duplex: Arc<Duplex>,
    lines: mpsc::Receiver<String>,
    write: SendLine,
    /// What the core sent the bridge, apart from microphone frames.
    sent: Arc<Mutex<Vec<String>>>,
    _backend: Arc<Mutex<ProcessBackend>>,
    started: Instant,
}

impl Bridge {
    fn start() -> Self {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap().to_path_buf();
        let python = std::env::var_os("VAYUN_QA_BRIDGE_PYTHON")
            .map(PathBuf::from)
            .unwrap_or_else(|| root.join(r"bridge\.venv\Scripts\python.exe"));
        let invocation = Invocation {
            program: python,
            cwd: root.join("bridge"),
            args: vec!["-u".into(), "-m".into(), "openskydive_bridge".into()],
            env: vec![],
        };
        let (tx, lines) = mpsc::channel();
        let backend = ProcessBackend::spawn(
            &invocation,
            move |line| {
                let _ = tx.send(line);
            },
            || {},
        )
        .unwrap();
        let backend = Arc::new(Mutex::new(backend));
        let writer = backend.clone();
        let sent: Arc<Mutex<Vec<String>>> = Arc::default();
        let noted = sent.clone();
        let write: SendLine = Arc::new(move |line| {
            if !line.contains("\"voice_pcm\"") {
                noted.lock().unwrap().push(line.to_owned());
            }
            let _ = writer.lock().unwrap().send(line);
        });
        let duplex = Arc::new(Duplex::default());
        *duplex.test_device.lock().unwrap() = Some(counted);
        Self {
            duplex,
            lines,
            write,
            sent,
            _backend: backend,
            started: Instant::now(),
        }
    }

    fn t(&self) -> f32 {
        self.started.elapsed().as_secs_f32()
    }

    fn voice_on(&self) {
        self.duplex.request();
        (self.write)(r#"{"dir":"command","type":"set_live_voice","on":true,"voice_provider":"qwen"}"#);
    }

    /// The next line from the bridge, after the core's duplex has seen it (as `Agent` does).
    fn next(&self, within: Duration) -> Option<(Value, bool)> {
        let line = self.lines.recv_timeout(within).ok()?;
        let consumed = self.duplex.receive(&line, self.write.clone());
        Some((serde_json::from_str(&line).unwrap_or(Value::Null), consumed))
    }

    fn generation_and_queue(&self) -> Option<(u64, usize)> {
        self.duplex.active.lock().unwrap().as_ref().map(|stream| {
            (
                stream.generation.load(Ordering::Acquire),
                stream.speaker.queue.lock().unwrap().len(),
            )
        })
    }
}

#[test]
#[ignore = "live Qwen through a relay; set VAYUN_VOICE_WAV to a recording"]
fn windows_device_with_a_recording_reaches_qwen_and_cuts() {
    let path = std::env::var_os("VAYUN_VOICE_WAV").expect("a recording");
    let wav = crate::voice::frames::read_wav(&std::fs::read(path).unwrap()).unwrap();
    let recording = wav.samples.len() as f32 / wav.rate as f32;
    let bridge = Bridge::start();
    std::thread::sleep(Duration::from_secs(2));
    bridge.voice_on();
    let (mut ready, mut request, mut audio, mut cuts, mut max_queue) = (None, None, 0, Vec::new(), 0);
    let mut first_audio = None;
    let mut intents = Vec::new();
    let mut last_generation = 0;
    let mut barge_cut = None;
    let mut last_audio = None;
    let deadline = Instant::now() + Duration::from_secs(240);
    while Instant::now() < deadline {
        let Some((event, consumed)) = bridge.next(Duration::from_millis(50)) else {
            if let Some((generation, queue)) = bridge.generation_and_queue() {
                max_queue = max_queue.max(queue);
                last_generation = generation;
            }
            continue;
        };
        let kind = event["type"].as_str().unwrap_or("").to_owned();
        if kind != "voice_audio" {
            println!("{:7.2}s {kind} {}", bridge.t(), if consumed { "(core)" } else { "" });
        }
        match kind.as_str() {
            "voice_ready" => ready = Some(bridge.t()),
            "voice_request" => {
                println!("         transcript: {}", event["text"]);
                request = Some(bridge.t());
            }
            "voice_intent" => intents.push(event["intent"].to_string()),
            "voice_audio" => {
                audio += 1;
                first_audio.get_or_insert(bridge.t());
                last_audio = Some(bridge.t());
                if audio == 5 && !BARGE.swap(true, Ordering::AcqRel) {
                    println!("{:7.2}s speaking over the reply after {audio} packets", bridge.t());
                }
            }
            "voice_cut" => {
                let (generation, queue) = bridge.generation_and_queue().unwrap_or_default();
                println!("         generation {last_generation} -> {generation}, queue after cut {queue}");
                cuts.push((bridge.t(), audio));
                if BARGE.load(Ordering::Acquire) {
                    barge_cut.get_or_insert((bridge.t(), audio));
                }
                last_generation = generation;
            }
            "voice_device_failed" | "live_voice" if event["on"] == false || kind == "voice_device_failed" => {
                println!("         {event}");
                if kind == "voice_device_failed" || ready.is_some() {
                    break;
                }
            }
            _ => {}
        }
        if let Some((generation, queue)) = bridge.generation_and_queue() {
            max_queue = max_queue.max(queue);
            last_generation = last_generation.max(generation);
        }
        if ready.is_some_and(|at| bridge.t() > at + recording + 15.0) {
            break;
        }
    }
    std::thread::sleep(Duration::from_millis(300));
    let left = bridge.generation_and_queue();
    println!(
        "RESULT ready={ready:?} frames_up={} request={request:?} intents={intents:?} audio_packets={audio} \
         first_audio={first_audio:?} cuts={cuts:?} barge_cut={barge_cut:?} last_audio={last_audio:?} max_queue={max_queue} queue_now={left:?} device_alive={}",
        FRAMES.load(Ordering::Relaxed),
        bridge.duplex.active.lock().unwrap().as_ref().is_some_and(|s| !s.stopped.load(Ordering::Acquire)),
    );
    (bridge.write)(r#"{"dir":"command","type":"set_live_voice","on":false}"#);
    std::thread::sleep(Duration::from_millis(500));
    assert!(ready.is_some() && request.is_some() && audio > 0 && barge_cut.is_some());
    assert!(max_queue < MAX_PACKETS, "the device stopped taking reply audio");
}

#[test]
#[ignore = "opens the real default audio endpoints"]
fn windows_device_failure_reaches_the_bridge_with_its_reason() {
    assert!(std::env::var_os("VAYUN_VOICE_WAV").is_none());
    let bridge = Bridge::start();
    std::thread::sleep(Duration::from_secs(2));
    bridge.voice_on();
    let (mut ready, mut off) = (false, None);
    let deadline = Instant::now() + Duration::from_secs(60);
    while Instant::now() < deadline && off.is_none() {
        let Some((event, _)) = bridge.next(Duration::from_millis(200)) else {
            continue;
        };
        println!("{:7.2}s {}", bridge.t(), event);
        match event["type"].as_str() {
            Some("voice_ready") => ready = true,
            Some("live_voice") if ready && event["on"] == false => off = Some(event),
            _ => {}
        }
    }
    let failed = bridge
        .sent
        .lock()
        .unwrap()
        .iter()
        .find(|l| l.contains("voice_device_failed"))
        .cloned();
    println!("RESULT core_sent={failed:?} bridge_said={off:?}");
    assert!(off.is_some_and(|v| !v["reason"].as_str().unwrap_or("").is_empty()));
}
