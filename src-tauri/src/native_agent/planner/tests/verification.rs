//! Compare the former model-mediated proposal with the same fixed read
//! proposed by the local worker. No model, transport, driver or approval.
use super::*;
use std::sync::atomic::AtomicUsize;

const FEEDBACK: &str = "Input dispatched. Read the window again to verify its effect.";

#[test]
#[ignore = "offline proposal latency, first and 30 warm iterations per path"]
fn verification_benchmark() {
    let mut launch = configured("ollama", None);
    launch.args = vec!["--native-agent".into(), "--local-visual".into()];
    let mut planner = Planner::fixture_pending_input(&launch);
    let history = planner.conversation.history.clone();
    let remaining = planner.remaining;
    let read = json!({"version":1,"kind":"read","app":"Notes","view":"image"});
    let reply = serde_json::to_vec(&answer(&json!({"action":read}).to_string())).unwrap();
    let cancel = AtomicBool::new(false);
    let requests = AtomicUsize::new(0);
    let mut samples = [Vec::with_capacity(31), Vec::with_capacity(31)];
    for round in 0..31 {
        // Alternate order so neither path always runs second.
        for variant in [round % 2, 1 - round % 2] {
            planner.conversation.history = history.clone();
            planner.remaining = remaining;
            let before = requests.load(Ordering::Relaxed);
            let start = Instant::now();
            let turn = if variant == 0 {
                planner.next_with(Some(FEEDBACK), None, &cancel, async |_, destination, body, _| {
                    let (Destination::Local(_), Request::LocalVisual(payload, None)) = (destination, body) else {
                        panic!("expected one local text request without an image")
                    };
                    std::hint::black_box(payload);
                    requests.fetch_add(1, Ordering::Relaxed);
                    decode_local(&reply, None).ok_or(INVALID)
                })
            } else {
                planner.verification(FEEDBACK, &cancel)
            };
            samples[variant].push(start.elapsed().as_nanos() as u64);
            assert!(matches!(turn,Ok(Turn::Action(ref a)) if a==&read));
            assert_eq!(requests.load(Ordering::Relaxed) - before, 1 - variant);
            assert_eq!(planner.remaining, remaining - (1 - variant));
            let steps = &planner.conversation.history;
            assert_eq!(steps.len(), 3);
            assert_eq!(steps[1]["action"], history[1]["action"]);
            assert_eq!(steps[1]["feedback"], FEEDBACK);
            assert_eq!(steps[2], json!({"action":read}));
        }
    }
    for (variant, elapsed) in samples.iter().enumerate() {
        let mut warm = elapsed[1..].to_vec();
        warm.sort_unstable();
        println!(
            "VERIFY_RESULT {}",
            json!({
                "variant":if variant==0 {"reference"} else {"native"},
                "mock_model_calls_per_proposal":1-variant,
                "first_ns":elapsed[0],"warm_ns":elapsed[1..],
                "median_ns":(warm[14]+warm[15]) as f64/2.0,"p95_ns":warm[28]
            })
        );
    }
}
