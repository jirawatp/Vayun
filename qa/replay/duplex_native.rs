// Only compiled in the Rust test binary. Never grant a recording access to a real desktop.
use super::*;
use crate::agent::Agent;
use crate::backend::{AgentBackend, Invocation, ProcessBackend};
use crate::voice::frames::{read_wav, Framer};
use serde_json::Value;
use std::path::Path;
use std::time::Instant;

static LISTENING: AtomicBool = AtomicBool::new(false);
static RUNNING: AtomicBool = AtomicBool::new(false);
static COMPLETED: AtomicBool = AtomicBool::new(false);
fn replay_ns() -> u64 {
    static CLOCK: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    CLOCK.get_or_init(Instant::now).elapsed().as_nanos() as u64
}

static FIRST_FRAME_NS: AtomicU64 = AtomicU64::new(0);
static CORRECTION_NS: AtomicU64 = AtomicU64::new(0);
static CUT_MS: AtomicU64 = AtomicU64::new(0);
static ENDED: AtomicBool = AtomicBool::new(false);

fn synthetic(
    sink: FrameSink,
    output: Output,
    generation: &AtomicU64,
    stopped: &AtomicBool,
    overflow: &AtomicBool,
) -> Result<(), String> {
    let load = |name| {
        if std::env::var_os("VAYUN_QA_QWEN_SCRIPT").is_some() {
            return (0..24)
                .map(|n| Frame {
                    samples: vec![if n < 8 { 0.0 } else { 0.25 }; 320],
                    t_ns: n * 20_000_000,
                })
                .collect::<Vec<_>>();
        }
        let file = Path::new(env!("CARGO_MANIFEST_DIR")).join("../build").join(name);
        let wav = read_wav(&std::fs::read(file).unwrap()).unwrap();
        Framer::new(wav.rate as f64).push(&wav.samples, 0)
    };
    let start_task = load("start.wav");
    let mut ask = None;
    let mut begin = None;
    let first = load("first.wav");
    let change = load("change.wav");
    let quiet = Frame {
        samples: vec![0.; 320],
        t_ns: 0,
    };
    let mut second = None;
    let start = Instant::now();
    let mut end = start;
    let mut epoch = 0;
    for n in 0..2400 {
        if stopped.load(Ordering::Acquire) {
            ENDED.store(true, Ordering::Release);
            return Ok(());
        }
        assert!(!overflow.load(Ordering::Acquire));
        let current = generation.load(Ordering::Acquire);
        let now = Instant::now();
        if current != epoch {
            if end > now
                && second.is_some_and(|at| n > at)
                && RUNNING.load(Ordering::Acquire)
                && !COMPLETED.load(Ordering::Acquire)
            {
                println!(
                    "cut during correction at frame {n} after {:?}, epoch {epoch} -> {current}",
                    second
                );
                println!(
                    "cut_from_correction_ms={}",
                    (replay_ns() - CORRECTION_NS.load(Ordering::Acquire)) / 1_000_000
                );
                CUT_MS.store((end - now).as_millis() as u64, Ordering::Release);
            }
            end = now;
            epoch = current;
        }
        while let Ok((seq, samples)) = output.try_recv() {
            if seq == epoch {
                end = end.max(now) + Duration::from_secs_f64(samples.len() as f64 / 48000.);
                if ask.is_some_and(|at| n > at + first.len()) && second.is_none() {
                    CORRECTION_NS.store(replay_ns(), Ordering::Release);
                    second = Some(n);
                }
            }
        }
        if RUNNING.load(Ordering::Acquire) {
            ask.get_or_insert(n + 70);
        }
        if LISTENING.load(Ordering::Acquire) && begin.is_none() {
            FIRST_FRAME_NS.store(replay_ns(), Ordering::Release);
            begin = Some(n);
        }
        let piece = match (ask, second) {
            (_, Some(at)) => change.get(n - at),
            (Some(at), None) => n.checked_sub(at).and_then(|i| first.get(i)),
            _ => begin.and_then(|at| start_task.get(n - at)),
        };
        sink(piece.unwrap_or(&quiet));
        std::thread::sleep(
            (start + Duration::from_millis(20 * (n + 1) as u64)).saturating_duration_since(Instant::now()),
        );
    }
    Err("No response before timeout".into())
}

#[test]
#[ignore = "paid live voice unless VAYUN_QA_QWEN_SCRIPT is set"]
fn duplex_native_replay() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let (tx, rx) = mpsc::channel();
    let ui = Invocation {
        program: "node".into(),
        cwd: root.into(),
        args: vec!["qa/replay/duplex_controller.mjs".into()],
        env: vec![],
    };
    let from_ui = tx.clone();
    let mut controller = ProcessBackend::spawn(
        &ui,
        move |line| {
            let _ = from_ui.send((true, line));
        },
        || {},
    )
    .unwrap();
    let agent = Agent::new(
        move || Invocation {
            program: root.join("bridge/.venv/bin/python"),
            cwd: root.into(),
            args: vec!["-u".into(), "qa/replay/duplex_pipe.py".into()],
            env: vec![],
        },
        Arc::new(move |line| {
            let _ = tx.send((false, line));
        }),
    );
    *agent.duplex.test_device.lock().unwrap() = Some(synthetic);
    let mut spoken = false;
    let mut submitted = false;
    let mut taken = false;
    let mut held = 0;
    let mut changed = false;
    let mut correction = false;
    let started = Instant::now();
    loop {
        assert!(started.elapsed().as_secs() < 60);
        let (command, line) = rx.recv_timeout(Duration::from_secs(25)).unwrap();
        let v: Value = serde_json::from_str(&line).unwrap();
        let kind = v["type"].as_str().unwrap();
        println!("{:.2}s {kind}", started.elapsed().as_secs_f32());
        if kind == "live_voice" {
            println!("cost={}", v["spent_usd"]);
        }
        if kind == "voice_intent" {
            println!("intent={} done={}", v["intent"], v["done"]);
        }
        if command {
            if kind == "start" {
                let request = v["text"].as_str().unwrap().to_lowercase();
                assert!(spoken && (request.contains("first row") || request.contains("第一行")));
                println!(
                    "first_frame_to_start_ms={}",
                    (replay_ns() - FIRST_FRAME_NS.load(Ordering::Acquire)) / 1_000_000
                );
                submitted = true;
            }
            if kind == "set_live_voice" && v["on"] == true {
                agent.duplex.request();
            }
            if kind == "follow_up" {
                correction = v["steer"] == true && v["task"] == "rows";
            }
            agent.send(&line);
        } else {
            assert!(!matches!(kind, "voice_audio" | "voice_cut"));
            match kind {
                "voice_listening" => LISTENING.store(true, Ordering::Release),
                "voice_request" => spoken = v["submit"] == true,
                "thinking" if submitted => RUNNING.store(true, Ordering::Release),
                "paused" => held += 1,
                "steer" => {
                    taken = v["state"] == "taken";
                    if taken {
                        println!(
                            "correction_to_taken_ms={}",
                            (replay_ns() - CORRECTION_NS.load(Ordering::Acquire)) / 1_000_000
                        );
                    }
                }
                "done" if v["summary"] == "Read row two" => {
                    COMPLETED.store(true, Ordering::Release);
                    changed = true;
                    agent.tell_if_running(r#"{"dir":"command","type":"private_mode","on":true}"#);
                }
                "live_voice" if v["on"] == false => {
                    println!("voice off, billed={}", v["spent_usd"]);
                    break;
                }
                _ => {}
            }
            controller.send(&line).unwrap();
        }
    }
    std::thread::sleep(Duration::from_millis(100));
    let cut = CUT_MS.load(Ordering::Acquire);
    println!("held={held} cut_remaining_ms={cut} follow_up={correction} taken={taken} changed={changed}");
    assert!(
        spoken && submitted && cut > 0 && held >= 1 && correction && taken && changed && ENDED.load(Ordering::Acquire)
    );
}
