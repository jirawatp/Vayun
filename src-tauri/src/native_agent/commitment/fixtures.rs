//! Shared with the checkout Python reference. Only synthetic labels here.
use super::{label::risky_element, risky_words};
use serde_json::json;
use std::time::Instant;

type Check = fn(&str) -> bool;

const WORDS: &str = include_str!("../../../../qa/windows-runtime/commitment-cases.json");
const LABELS: &str = include_str!("../../../../qa/windows-runtime/commitment-labels.json");

fn inputs() -> [(&'static str, usize, Check); 2] {
    [(WORDS, 100, risky_words), (LABELS, 70, risky_element)]
}

#[test]
fn matched_reference_decisions() {
    for (input, size, check) in inputs() {
        let cases: Vec<(String, bool)> = serde_json::from_str(input).unwrap();
        assert_eq!(cases.len(), size);
        let mismatches = cases
            .iter()
            .enumerate()
            .filter_map(|(i, (text, expected))| (check(text) != *expected).then_some(i))
            .collect::<Vec<_>>();
        assert!(mismatches.is_empty(), "batch {size}, mismatched indices {mismatches:?}");
    }
}

#[test]
#[ignore = "one release host, compare with qa/bench_commitment.py"]
fn warning_benchmark() {
    for (input, size, check) in inputs() {
        let cases: Vec<(String, bool)> = serde_json::from_str(input).unwrap();
        assert_eq!(cases.len(), size);
        let mut elapsed = Vec::with_capacity(31);
        for _ in 0..31 {
            let start = Instant::now();
            let results = cases.iter().map(|(t, _)| check(t)).collect::<Vec<_>>();
            elapsed.push(start.elapsed().as_nanos() as u64);
            assert!(results
                .iter()
                .zip(&cases)
                .all(|(actual, (_, expected))| actual == expected));
        }
        let mut warm = elapsed[1..].to_vec();
        warm.sort_unstable();
        println!(
            "WARNING_RESULT {}",
            json!({"selector":"rust","batch":size,"first_ns":elapsed[0],
            "warm_ns":elapsed[1..],"median_ns":(warm[14]+warm[15]) as f64 / 2.0,"p95_ns":warm[28]})
        );
    }
}
