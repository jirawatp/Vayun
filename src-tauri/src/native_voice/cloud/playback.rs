//! Reply audio on its way to the speaker. The model sends a reply faster than it is heard and the device keeps only
//! 32 packets, so the rest waits here, bounded, and goes out as it is needed.
use std::collections::VecDeque;
use std::time::{Duration, Instant};

/// 24 kHz mono PCM16.
const BYTES_PER_S: u64 = 48_000;
/// 200 ms: the largest packet `voice::duplex` takes.
pub(super) const PACKET: usize = 9_600;
/// What the device may hold unplayed. Less than its 32 packets, and enough to cover a slow send.
const AHEAD: Duration = Duration::from_secs(3);
/// A packet that is not full waits for more of the reply until the device runs this low.
const LOW: Duration = Duration::from_millis(300);
/// One minute. A reply is asked to be a sentence or two.
const MOST: usize = 60 * BYTES_PER_S as usize;

#[derive(Default)]
pub(super) struct Playback {
    waiting: VecDeque<u8>,
    /// When the audio already handed to the device ends, by its length.
    until: Option<Instant>,
    /// The reply passed [`MOST`]: the rest of it is not played, so that no sample is split.
    overfull: bool,
}

impl Playback {
    pub(super) fn push(&mut self, pcm: &[u8]) {
        if self.overfull {
            return;
        }
        let room = MOST - self.waiting.len();
        self.overfull = pcm.len() > room;
        self.waiting.extend(&pcm[..pcm.len().min(room)]);
    }

    /// The next packet the device should have now, if any.
    pub(super) fn next(&mut self, now: Instant) -> Option<Vec<u8>> {
        let ahead = self
            .until
            .map_or(Duration::ZERO, |end| end.saturating_duration_since(now));
        let size = self.waiting.len().min(PACKET) & !1;
        if size == 0 || ahead >= AHEAD || (size < PACKET && ahead >= LOW) {
            return None;
        }
        let packet: Vec<u8> = self.waiting.drain(..size).collect();
        self.until = Some(now + ahead + Duration::from_micros(size as u64 * 1_000_000 / BYTES_PER_S));
        Some(packet)
    }

    /// The reply is complete: half a sample left over belongs to nothing.
    pub(super) fn finish(&mut self) {
        if self.waiting.len() % 2 == 1 {
            self.waiting.pop_back();
        }
        self.overfull = false;
    }

    pub(super) fn clear(&mut self) {
        *self = Self::default();
    }

    #[cfg(test)]
    fn playing(&self, now: Instant) -> bool {
        !self.waiting.is_empty() || self.until.is_some_and(|end| end > now)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packets_fit_the_device_and_never_run_far_ahead_of_it() {
        let start = Instant::now();
        let mut playback = Playback::default();
        assert!(playback.next(start).is_none() && !playback.playing(start));
        playback.push(&vec![1; 10 * BYTES_PER_S as usize]);
        let mut sent = 0;
        while let Some(packet) = playback.next(start) {
            assert_eq!(packet.len(), PACKET);
            sent += 1;
        }
        assert_eq!(sent, 15, "three seconds, and the device holds 32 packets");
        let later = start + Duration::from_millis(100);
        assert!(playback.next(later).is_some(), "room for one more as the device plays");
        assert!(playback.next(later).is_none());
        playback.clear();
        assert!(playback.next(start).is_none() && !playback.playing(start));
    }

    #[test]
    fn a_short_packet_waits_for_more_only_while_the_device_has_enough() {
        let start = Instant::now();
        let mut playback = Playback::default();
        playback.push(&[1; 4_800]);
        assert_eq!(
            playback.next(start).unwrap().len(),
            4_800,
            "the first words are not held back"
        );
        playback.push(&[2; PACKET]);
        assert_eq!(playback.next(start).unwrap().len(), PACKET);
        playback.push(&[3; 480]);
        assert!(playback.next(start).is_none(), "300 ms are still queued");
        assert_eq!(playback.next(start + Duration::from_millis(1)).unwrap(), [3; 480]);
    }

    #[test]
    fn samples_split_between_two_deltas_stay_whole_and_a_long_reply_is_bounded() {
        let start = Instant::now();
        let mut playback = Playback::default();
        playback.push(&[1, 2, 3]);
        assert_eq!(playback.next(start).unwrap(), [1, 2]);
        playback.push(&[4, 5]);
        assert_eq!(playback.next(start).unwrap(), [3, 4]);
        playback.finish();
        assert!(playback.waiting.is_empty());
        playback.push(&vec![7; MOST + 1]);
        playback.push(&[8; 2]);
        assert_eq!(playback.waiting.len(), MOST);
        assert!(!playback.waiting.contains(&8));
        playback.finish();
        assert!(!playback.overfull);
    }
}
