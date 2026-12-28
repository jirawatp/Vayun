//! What this computer hears by itself: Silero says when the person speaks, and the recognizer of short commands what
//! they said. Both run on `native/speech`. They hold raw handles, so each is made, used and dropped on one thread.
use super::{Recognizer, FRAME};
use vayun_speech::detector::{Detector, Kind};
use vayun_speech::sherpa;
use vayun_voice_session::{words, Ear, EarFault};

/// 500 ms without speech end a sentence, as in speech_detect.py.
const END_BLOCKS: u32 = 25;
/// 12 seconds. A local pause word is short, so its recognizer never grows on endless speech.
const MAX_BLOCKS: usize = 600;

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

/// Only whether a sentence holds the task, for a task that listens without cloud voice.
pub(super) struct PauseWords<L, E> {
    listener: L,
    ear: E,
    /// Frames of the sentence being said.
    blocks: usize,
}

impl<L: Listener, E: Ear> PauseWords<L, E> {
    pub(super) fn new(listener: L, ear: E) -> Self {
        Self {
            listener,
            ear,
            blocks: 0,
        }
    }
}

fn holds(words: Result<String, EarFault>) -> Option<bool> {
    let words = words.ok()?;
    Some(!words.is_empty() && words::hold(&words))
}

impl<L: Listener, E: Ear> Recognizer for PauseWords<L, E> {
    fn hear(&mut self, frame: &[u8; FRAME]) -> Option<bool> {
        let heard = self.listener.feed(frame)?;
        let speaking = heard.speaking;
        let ends = match heard.found {
            // The onset already holds this frame. It is never heard twice.
            Some(Found::Start(preroll)) if self.blocks == 0 && speaking => {
                self.ear.begin().ok()?;
                self.blocks = preroll.len() / FRAME;
                return holds(self.ear.accept(&preroll));
            }
            Some(Found::End) if self.blocks != 0 && !speaking => true,
            None if speaking == (self.blocks != 0) => false,
            // Silero alone takes no onset back, and speech never changes without an edge.
            _ => return None,
        };
        if self.blocks == 0 {
            return Some(false);
        }
        self.blocks += 1;
        if self.blocks > MAX_BLOCKS {
            return None;
        }
        let hold = holds(self.ear.accept(frame))?;
        if !ends {
            return Some(hold);
        }
        self.blocks = 0;
        Some(holds(self.ear.finish())? || hold)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::{Cell, RefCell};
    use std::collections::VecDeque;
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

    struct Scripted {
        words: Rc<RefCell<VecDeque<Option<&'static str>>>>,
        heard: Rc<Cell<usize>>,
    }

    impl Ear for Scripted {
        fn begin(&mut self) -> Result<(), EarFault> {
            self.heard.set(0);
            Ok(())
        }
        fn accept(&mut self, pcm: &[u8]) -> Result<String, EarFault> {
            self.heard.set(self.heard.get() + pcm.len());
            self.finish()
        }
        fn finish(&mut self) -> Result<String, EarFault> {
            let next = self.words.borrow_mut().pop_front().unwrap_or(Some(""));
            next.map(str::to_owned).ok_or(EarFault)
        }
    }

    fn pause_words(words: &[Option<&'static str>]) -> (PauseWords<Silero, Scripted>, Rc<Cell<usize>>) {
        let heard = Rc::new(Cell::new(0));
        let ear = Scripted {
            words: Rc::new(RefCell::new(words.iter().copied().collect())),
            heard: heard.clone(),
        };
        (PauseWords::new(silero(Rc::new(Cell::new(1))), ear), heard)
    }

    #[test]
    fn only_a_holding_word_holds_and_no_frame_is_heard_twice() {
        let (mut words, heard) = pause_words(&[Some(""), Some("open the"), Some("open the notes")]);
        assert_eq!(words.hear(&QUIET), Some(false));
        for _ in 0..4 {
            assert_eq!(words.hear(&LOUD), Some(false));
        }
        assert_eq!(heard.get(), 5 * FRAME);

        let (mut words, _) = pause_words(&[Some(""), Some("stop")]);
        assert_eq!(
            [(); 3].map(|()| words.hear(&LOUD)),
            [Some(false), Some(false), Some(true)]
        );
    }

    #[test]
    fn the_last_words_count_and_a_recognizer_that_fails_or_never_ends_is_no_answer() {
        let mut said = vec![Some(""); END_BLOCKS as usize + 1];
        said.push(Some("wait"));
        let (mut words, _) = pause_words(&said);
        words.hear(&LOUD);
        words.hear(&LOUD);
        for _ in 1..END_BLOCKS {
            assert_eq!(words.hear(&QUIET), Some(false));
        }
        assert_eq!(words.hear(&QUIET), Some(true));
        assert_eq!(words.hear(&QUIET), Some(false), "the next sentence is new");

        let (mut words, _) = pause_words(&[None]);
        words.hear(&LOUD);
        assert_eq!(words.hear(&LOUD), None);

        let (mut words, _) = pause_words(&[]);
        let ended = (0..=MAX_BLOCKS + 1).position(|_| words.hear(&LOUD).is_none());
        assert_eq!(ended, Some(MAX_BLOCKS));
    }
}
