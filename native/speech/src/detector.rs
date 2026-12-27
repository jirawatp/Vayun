//! Streaming 16 kHz mono PCM16LE onset detection, matching speech_detect.py.
//! The caller owns the optional Silero model and keeps its state between calls.

use std::collections::VecDeque;

const BLOCK_MS: u64 = 20;
const SAMPLES: usize = 320;
const BLOCK_BYTES: usize = SAMPLES * 2;
const PREROLL: usize = 15; // 300 ms, including both onset blocks
const HISTORY: usize = 150; // 3 seconds
const CONFIRM: u8 = 15;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Energy,
    Floor,
    Silero,
    Either,
    Confirm,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Edge {
    pub kind: &'static str,
    pub at_ms: u64,
    pub preroll: Vec<u8>,
}

/// RMS in sample units. Widen before squaring, including i16::MIN.
pub fn rms(block: &[i16]) -> f64 {
    if block.is_empty() {
        return 0.0;
    }
    let sum: i64 = block.iter().map(|&s| i64::from(s) * i64::from(s)).sum();
    (sum as f64 / block.len() as f64).sqrt()
}

/// Both views are bounded. Remove the oldest value before inserting a new
/// one, so neither growing a buffer nor sorting a copy is needed per block.
struct Floor {
    recent: VecDeque<f64>,
    sorted: Vec<f64>,
}

impl Floor {
    fn new() -> Self {
        Self {
            recent: VecDeque::with_capacity(HISTORY),
            sorted: Vec::with_capacity(HISTORY),
        }
    }

    fn observe(&mut self, level: f64) -> f64 {
        if self.recent.len() == HISTORY {
            let oldest = self.recent.pop_front().unwrap();
            if oldest == level {
                self.recent.push_back(level);
                return self.sorted[HISTORY / 10];
            }
            let index = self.sorted.partition_point(|&v| v < oldest);
            self.sorted.remove(index);
        }
        self.recent.push_back(level);
        let index = self.sorted.partition_point(|&v| v < level);
        self.sorted.insert(index, level);
        self.sorted[self.sorted.len() / 10]
    }
}

pub struct Detector {
    kind: Kind,
    partial: [u8; BLOCK_BYTES],
    filled: usize,
    preroll: VecDeque<[u8; BLOCK_BYTES]>,
    min_rms: f64,
    margin: f64,
    energy_floor: f64,
    floor: Option<Floor>,
    blocks: u64,
    start_block: u64,
    onset: bool,
    speaking: bool,
    awaiting: u8,
    quiet: u32,
    end_blocks: u32,
    continuation: u32,
}

impl Detector {
    pub fn new(kind: Kind) -> Self {
        let min_rms = 32768.0 * 10_f64.powf(-50.0 / 20.0);
        let margin_db = if kind == Kind::Energy { 12.0 } else { 9.0 };
        Self {
            kind,
            partial: [0; BLOCK_BYTES],
            filled: 0,
            preroll: VecDeque::with_capacity(PREROLL),
            min_rms,
            margin: 10_f64.powf(margin_db / 20.0),
            energy_floor: min_rms,
            floor: matches!(kind, Kind::Floor | Kind::Either | Kind::Confirm).then(Floor::new),
            blocks: 0,
            start_block: 0,
            onset: false,
            speaking: false,
            awaiting: 0,
            quiet: 0,
            end_blocks: 25,
            continuation: 0,
        }
    }

    pub fn speaking(&self) -> bool {
        self.speaking
    }

    pub fn voiced_now(&self) -> bool {
        self.speaking && self.quiet == 0
    }

    pub fn speech_s(&self) -> f64 {
        if !self.speaking {
            return 0.0;
        }
        let span = self.blocks - self.start_block - u64::from(self.quiet);
        (span * BLOCK_MS) as f64 / 1000.0
    }

    pub fn end_blocks(&self) -> u32 {
        self.end_blocks
    }

    pub fn set_end_blocks(&mut self, n: u32) {
        self.end_blocks = n;
    }

    pub fn continuation_blocks(&self) -> u32 {
        self.continuation
    }

    pub fn set_continuation_blocks(&mut self, n: u32) {
        self.continuation = n;
    }

    /// Keep even a single trailing byte until the next call. A missing
    /// required model result aborts the feed, never substituting silence.
    pub fn feed(
        &mut self,
        mut bytes: &[u8],
        mut model: impl FnMut(&[i16; SAMPLES]) -> Option<bool>,
        mut emit: impl FnMut(Edge),
    ) -> Option<()> {
        while !bytes.is_empty() {
            let take = bytes.len().min(BLOCK_BYTES - self.filled);
            self.partial[self.filled..self.filled + take].copy_from_slice(&bytes[..take]);
            self.filled += take;
            bytes = &bytes[take..];
            if self.filled < BLOCK_BYTES {
                break;
            }
            self.filled = 0;
            let mut samples = [0; SAMPLES];
            for (sample, pair) in samples.iter_mut().zip(self.partial.as_chunks::<2>().0) {
                *sample = i16::from_le_bytes([pair[0], pair[1]]);
            }
            let loud = self.loud(&samples);
            // Even when loud, Either and Confirm must advance the model.
            let heard = match self.kind {
                Kind::Energy | Kind::Floor => false,
                Kind::Silero | Kind::Either | Kind::Confirm => model(&samples)?,
            };
            if let Some(edge) = self.advance(loud, heard) {
                emit(edge);
            }
        }
        Some(())
    }

    fn loud(&mut self, samples: &[i16; SAMPLES]) -> bool {
        if let Some(floor) = &mut self.floor {
            let level = rms(samples);
            return level > floor.observe(level).max(self.min_rms) * self.margin;
        }
        if self.kind != Kind::Energy {
            return false;
        }
        let level = rms(samples);
        let loud = level > self.energy_floor * self.margin;
        if !loud {
            self.energy_floor = self.min_rms.max(0.95 * self.energy_floor + 0.05 * level);
        }
        loud
    }

    fn advance(&mut self, loud: bool, heard: bool) -> Option<Edge> {
        self.blocks += 1;
        if self.preroll.len() == PREROLL {
            self.preroll.pop_front();
        }
        self.preroll.push_back(self.partial);
        let confirm = self.kind == Kind::Confirm;
        if !self.speaking {
            // Two consecutive positives. Only the second block can confirm
            // a loud onset, even if Silero heard the first.
            let voiced = loud || heard;
            if !voiced || !self.onset {
                self.onset = voiced;
                return None;
            }
            self.onset = false;
            self.quiet = 0;
            self.speaking = true;
            self.start_block = self.blocks - 2;
            self.awaiting = if confirm && !heard { CONFIRM } else { 0 };
            let mut preroll = Vec::with_capacity(self.preroll.len() * BLOCK_BYTES);
            for block in &self.preroll {
                preroll.extend_from_slice(block);
            }
            self.preroll.clear();
            return Some(Edge {
                kind: "start",
                at_ms: self.start_block * BLOCK_MS,
                preroll,
            });
        }
        if self.awaiting != 0 {
            // A positive on the deadline wins. Do not count a quiet tail
            // while the model is still deciding whether this was speech.
            if heard {
                self.awaiting = 0;
            } else {
                self.awaiting -= 1;
                if self.awaiting == 0 {
                    self.speaking = false;
                    return Some(Edge {
                        kind: "cancel",
                        at_ms: self.blocks * BLOCK_MS,
                        preroll: Vec::new(),
                    });
                }
            }
            return None;
        }
        let voiced = heard || (!confirm && loud);
        self.quiet = if voiced { 0 } else { self.quiet + 1 };
        // Confirm uses only Silero after onset and ignores continuation.
        let end = if confirm {
            self.end_blocks
        } else {
            self.end_blocks.max(self.continuation)
        };
        if self.quiet < end {
            return None;
        }
        if !confirm {
            self.continuation = 0;
        }
        self.speaking = false;
        Some(Edge {
            kind: "end",
            at_ms: (self.blocks - u64::from(self.quiet)) * BLOCK_MS,
            preroll: Vec::new(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pcm(value: i16, blocks: usize) -> Vec<u8> {
        value.to_le_bytes().repeat(SAMPLES * blocks)
    }

    fn run(detector: &mut Detector, bytes: &[u8]) -> Vec<Edge> {
        let mut edges = Vec::new();
        detector
            .feed(
                bytes,
                |_| panic!("unexpected model call"),
                |e| edges.push(e),
            )
            .unwrap();
        edges
    }

    fn times(edges: &[Edge]) -> Vec<(&'static str, u64)> {
        edges.iter().map(|e| (e.kind, e.at_ms)).collect()
    }

    #[test]
    fn odd_chunks_preserve_signed_samples_and_the_whole_preroll_window() {
        assert_eq!(rms(&[i16::MIN; SAMPLES]), 32768.0);
        assert_eq!(rms(&[0, -5, 5, 0]), 12.5_f64.sqrt());
        let mut detector = Detector::new(Kind::Silero);
        let mut stream = Vec::new();
        for value in -20..=21 {
            stream.extend(pcm(value, 1));
        }
        let mut calls = 0;
        let mut edges = Vec::new();
        for chunk in stream.chunks(137) {
            detector
                .feed(
                    chunk,
                    |samples| {
                        assert_eq!(samples, &[calls - 20; SAMPLES]);
                        calls += 1;
                        Some(matches!(calls, 16 | 17))
                    },
                    |edge| edges.push(edge),
                )
                .unwrap();
        }
        assert_eq!(calls, 42);
        assert_eq!(times(&edges), [("start", 300), ("end", 340)]);
        assert_eq!(edges[0].preroll, stream[2 * BLOCK_BYTES..17 * BLOCK_BYTES]);
        assert!(edges[1].preroll.is_empty());
        assert!(!detector.speaking());
    }

    #[test]
    fn energy_counts_internal_gaps_but_never_the_trailing_silence() {
        let mut detector = Detector::new(Kind::Energy);
        assert_eq!(detector.end_blocks(), 25);
        assert_eq!(detector.continuation_blocks(), 0);
        let start = run(
            &mut detector,
            &[pcm(0, 30), pcm(6000, 60), pcm(0, 20)].concat(),
        );
        assert_eq!(times(&start), [("start", 600)]);
        assert!(detector.speaking() && !detector.voiced_now());
        assert_eq!(detector.speech_s(), 1.2);
        assert!(run(&mut detector, &pcm(6000, 20)).is_empty());
        assert_eq!(detector.speech_s(), 2.0);
        assert!(detector.voiced_now());
        assert_eq!(times(&run(&mut detector, &pcm(0, 25))), [("end", 2600)]);
        assert_eq!(detector.speech_s(), 0.0);
        run(&mut detector, &pcm(6000, 2));
        assert_eq!(detector.speech_s(), 0.04);
    }

    #[test]
    fn floor_includes_this_block_and_adapts_to_steady_noise() {
        let mut floor = Detector::new(Kind::Floor);
        assert!(run(&mut floor, &pcm(1500, 150)).is_empty());
        let input = [pcm(0, 50), pcm(1500, 300)].concat();
        // With 15 quiet values left, sorted[150 / 10] is already loud.
        assert_eq!(
            times(&run(&mut floor, &input)),
            [("start", 4000), ("end", 6680)]
        );
        assert!(!floor.speaking());
        assert_eq!(times(&run(&mut floor, &pcm(6000, 2))), [("start", 10000)]);
        let mut energy = Detector::new(Kind::Energy);
        assert_eq!(times(&run(&mut energy, &input)), [("start", 1000)]);
        assert!(energy.voiced_now());
    }

    #[test]
    fn floor_matches_a_sorted_window_across_wraps_and_duplicate_levels() {
        let mut floor = Floor::new();
        let mut levels = Vec::new();
        for i in 0..800 {
            let level = f64::from((i * 17 + i / 7) % 83);
            levels.push(level);
            let mut ordered = levels[levels.len().saturating_sub(HISTORY)..].to_vec();
            ordered.sort_unstable_by(f64::total_cmp);
            assert_eq!(floor.observe(level), ordered[ordered.len() / 10]);
        }
    }

    #[test]
    fn either_advances_both_sources_and_a_model_failure_is_not_silence() {
        let mut detector = Detector::new(Kind::Either);
        let mut calls = 0;
        let mut edges = Vec::new();
        let bytes = [pcm(0, 10), pcm(6000, 1), pcm(0, 26)].concat();
        detector
            .feed(
                &bytes,
                |_| {
                    calls += 1;
                    Some(calls == 12)
                },
                |e| edges.push(e),
            )
            .unwrap();
        assert_eq!(calls, 37);
        assert_eq!(times(&edges), [("start", 200), ("end", 240)]);
        for kind in [Kind::Silero, Kind::Either, Kind::Confirm] {
            let mut detector = Detector::new(kind);
            assert_eq!(detector.feed(&[0], |_| None, |_| panic!()), Some(()));
            assert_eq!(
                detector.feed(&[0; BLOCK_BYTES - 1], |_| None, |_| panic!()),
                None
            );
        }
    }

    #[test]
    fn continuation_extends_one_turn_and_only_start_clears_preroll() {
        let mut detector = Detector::new(Kind::Energy);
        detector.set_end_blocks(2);
        detector.set_continuation_blocks(4);
        let first = pcm(-4000, 2);
        let second = [pcm(0, 4), pcm(3000, 2)].concat();
        let edges = run(
            &mut detector,
            &[first.clone(), second.clone(), pcm(0, 2)].concat(),
        );
        assert_eq!(
            times(&edges),
            [("start", 0), ("end", 40), ("start", 120), ("end", 160)]
        );
        assert_eq!(edges[0].preroll, first);
        assert_eq!(edges[2].preroll, second);
        assert_eq!(detector.continuation_blocks(), 0);
        assert_eq!(detector.end_blocks(), 2);
    }

    #[test]
    fn confirm_requires_the_model_on_or_after_the_second_onset_block() {
        let mut detector = Detector::new(Kind::Confirm);
        let mut calls = 0;
        let mut edges = Vec::new();
        let bytes = [pcm(0, 11), pcm(5000, 1), pcm(0, 14)].concat();
        detector
            .feed(
                &bytes,
                |_| {
                    calls += 1;
                    Some(calls == 11)
                },
                |e| edges.push(e),
            )
            .unwrap();
        assert!(detector.voiced_now());
        assert_eq!(detector.speech_s(), 0.32);
        detector
            .feed(&pcm(0, 1), |_| Some(false), |e| edges.push(e))
            .unwrap();
        assert_eq!(times(&edges), [("start", 200), ("cancel", 540)]);
        assert!(!detector.speaking());
        assert!(edges[1].preroll.is_empty());
    }

    #[test]
    fn confirmation_on_the_deadline_wins_then_only_model_silence_ends_speech() {
        let mut detector = Detector::new(Kind::Confirm);
        detector.set_continuation_blocks(100);
        let bytes = [pcm(0, 10), pcm(6000, 42)].concat();
        let mut calls = 0;
        let mut edges = Vec::new();
        detector
            .feed(
                &bytes,
                |_| {
                    calls += 1;
                    Some(calls == 27)
                },
                |e| edges.push(e),
            )
            .unwrap();
        assert_eq!(times(&edges), [("start", 200), ("end", 540)]);
        assert_eq!(detector.continuation_blocks(), 100);
    }
}
