//! What this computer hears by itself: Silero says when the person speaks, and the recognizer of short commands what
//! they said. Both run on `native/speech`. They hold raw handles, so each is made, used and dropped on one thread.
use super::FRAME;
use vayun_speech::detector::{Detector, Kind};
use vayun_speech::sherpa;
use vayun_voice_session::{Ear, EarFault};

/// 500 ms without speech end a sentence, as in speech_detect.py.
const END_BLOCKS: u32 = 25;

pub(super) enum Found {
    /// The person began to speak. The sound from just before, up to and including this frame.
    Start(Vec<u8>),
    /// It was a noise.
    Cancel,
    End,
}

/// What one 20 ms frame changed.
pub(super) struct Heard {
    pub(super) found: Option<Found>,
    pub(super) speaking: bool,
    /// Seconds of speech in this sentence so far.
    pub(super) speech_s: f64,
}

pub(super) trait Listener {
    /// None when it failed. That is never taken for silence.
    fn feed(&mut self, frame: &[u8; FRAME]) -> Option<Heard>;
    /// Forget the sentence. False when no fresh detector could be made.
    fn reset(&mut self) -> bool;
}

/// The model's answer for one frame, with the state it keeps between frames.
type Model = Box<dyn FnMut(&[i16; FRAME / 2]) -> Option<bool>>;

pub(super) struct Silero {
    detector: Detector,
    model: Model,
    load: Box<dyn Fn() -> Option<Model>>,
}

fn detector() -> Detector {
    let mut detector = Detector::new(Kind::Silero);
    detector.set_end_blocks(END_BLOCKS);
    detector
}

impl Silero {
    /// `load` is asked again for every reset: a used model has heard the sentence that was cut off.
    pub(super) fn open(load: impl Fn() -> Option<Model> + 'static) -> Option<Self> {
        Some(Self {
            detector: detector(),
            model: load()?,
            load: Box::new(load),
        })
    }
}

impl Listener for Silero {
    fn feed(&mut self, frame: &[u8; FRAME]) -> Option<Heard> {
        let (mut edges, mut found) = (0, None);
        self.detector.feed(frame, &mut self.model, |edge| {
            edges += 1;
            found = match edge.kind {
                "start" => Some(Found::Start(edge.preroll)),
                "cancel" => Some(Found::Cancel),
                "end" => Some(Found::End),
                _ => None,
            };
        })?;
        // One whole frame leads to one edge at most, and to one this app knows.
        (edges <= 1 && found.is_some() == (edges == 1)).then_some(Heard {
            found,
            speaking: self.detector.speaking(),
            speech_s: self.detector.speech_s(),
        })
    }

    fn reset(&mut self) -> bool {
        let Some(model) = (self.load)() else { return false };
        (self.detector, self.model) = (detector(), model);
        true
    }
}

fn samples(pcm: &[u8]) -> Result<Vec<i16>, EarFault> {
    let (pairs, rest) = pcm.as_chunks::<2>();
    if !rest.is_empty() {
        return Err(EarFault);
    }
    Ok(pairs.iter().map(|pair| i16::from_le_bytes(*pair)).collect())
}

/// The recognizer of short commands.
pub(super) struct Commands(pub(super) sherpa::Spotter);

impl Ear for Commands {
    fn begin(&mut self) -> Result<(), EarFault> {
        self.0.begin().ok_or(EarFault)
    }

    fn accept(&mut self, pcm: &[u8]) -> Result<String, EarFault> {
        self.0.accept(&samples(pcm)?).map(str::to_owned).ok_or(EarFault)
    }

    fn finish(&mut self) -> Result<String, EarFault> {
        self.0.finish().map(str::to_owned).ok_or(EarFault)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;
    use std::rc::Rc;

    /// A detector whose model hears speech in every frame that is not zero, and fails on 0xff.
    fn silero(loads: Rc<Cell<usize>>) -> Silero {
        let load = move || {
            let left = loads.get().checked_sub(1)?;
            loads.set(left);
            Some(Box::new(|pcm: &[i16; FRAME / 2]| (pcm[0] != -1).then_some(pcm[0] != 0)) as Model)
        };
        Silero::open(load).unwrap()
    }

    const QUIET: [u8; FRAME] = [0; FRAME];
    const LOUD: [u8; FRAME] = [1; FRAME];

    #[test]
    fn a_sentence_starts_with_the_sound_before_it_and_ends_after_half_a_second() {
        let mut listener = silero(Rc::new(Cell::new(1)));
        for _ in 0..3 {
            let heard = listener.feed(&QUIET).unwrap();
            assert!(heard.found.is_none() && !heard.speaking);
        }
        assert!(
            listener.feed(&LOUD).unwrap().found.is_none(),
            "one frame may be a click"
        );
        let start = listener.feed(&LOUD).unwrap();
        let Some(Found::Start(preroll)) = start.found else {
            panic!("no start")
        };
        assert_eq!(preroll.len(), 5 * FRAME);
        assert!(preroll.ends_with(&LOUD) && preroll.starts_with(&QUIET) && start.speaking);
        assert!((start.speech_s - 0.04).abs() < 1e-9);
        for _ in 1..END_BLOCKS {
            assert!(listener.feed(&QUIET).unwrap().found.is_none());
        }
        let end = listener.feed(&QUIET).unwrap();
        assert!(matches!(end.found, Some(Found::End)) && !end.speaking);
    }

    #[test]
    fn a_failed_model_is_no_silence_and_a_reset_forgets_the_sentence() {
        let loads = Rc::new(Cell::new(2));
        let mut listener = silero(loads.clone());
        assert!(listener.feed(&[0xff; FRAME]).is_none());
        listener.feed(&LOUD).unwrap();
        assert!(listener.feed(&LOUD).unwrap().speaking);
        assert!(listener.reset());
        assert!(!listener.feed(&LOUD).unwrap().speaking);
        assert!(listener.feed(&LOUD).unwrap().found.is_some(), "a new sentence");
        assert!(!listener.reset(), "its files are gone");
    }

    #[test]
    fn half_a_sample_is_a_fault() {
        assert!(samples(&[1, 2, 3]).is_err());
        assert_eq!(samples(&[1, 0, 0xff, 0xff]).unwrap(), [1, -1]);
    }
}
