//! Voice with no cloud model: holding words pause the running task, and a sentence said while none runs is offered as a
//! draft. Nothing leaves this computer, and nothing starts, changes, resumes, ends or answers anything by itself.
//!
//! Only holding words count while a task runs. No other speech touches it, so talk in the room does not pause it. When
//! the recognizer fails, the task is paused: what was missed may have been "stop".

use crate::draft::may_offer;
use crate::event::Event;
use crate::hands::World;
use crate::output::Output;
use crate::speech::{Block, Ear, EarFault, Edge};
use crate::strings;
use crate::words;

/// A sentence longer than this ends here, so a loud room cannot keep one open.
const MAX_SPEECH_S: f64 = 30.0;

/// No Debug: it may hold what the person said.
#[derive(Default)]
pub struct LocalVoice {
    on: bool,
    /// A sentence said while no task runs is offered to the bar.
    dictates: bool,
    listening: bool,
    began: f64,
    /// Whether a task ran when the sentence began: such a sentence is no dictation.
    over_task: bool,
    paused: bool,
    out: Vec<Output>,
}

impl LocalVoice {
    pub fn turn_on(&mut self, dictates: bool) {
        *self = Self {
            on: true,
            dictates,
            ..Self::default()
        };
    }

    pub fn turn_off(&mut self) {
        *self = Self::default();
    }

    pub fn is_on(&self) -> bool {
        self.on
    }

    pub fn drain(&mut self) -> Vec<Output> {
        std::mem::take(&mut self.out)
    }

    /// The microphone, its detector or the recognizer failed: the task is paused and voice goes off, never on unheard.
    pub fn failed(&mut self, w: &mut World<'_>) {
        if std::mem::take(&mut self.on) {
            w.hands.pause();
            self.listening = false;
            self.alert(strings::INPUT_STOPPED);
        }
    }

    /// Microphone blocks were lost because this thread was late. A "stop" may be in them, so the task is paused, and the
    /// sentence being said is offered to nobody. Voice stays on.
    pub fn fell_behind(&mut self, w: &mut World<'_>) {
        if !self.on {
            return;
        }
        let open = std::mem::take(&mut self.listening);
        if w.hands.pause() {
            self.alert(strings::HELD_NOT_CAUGHT);
        } else if open && self.dictates && !w.hands.running() {
            self.alert(strings::SAY_AGAIN);
        }
    }

    pub fn mic(&mut self, w: &mut World<'_>, ear: &mut dyn Ear, block: &Block<'_>) {
        if !self.on {
            return;
        }
        let heard = self.listen(w, ear, block);
        if heard.is_err() {
            self.failed(w);
        }
    }

    fn listen(&mut self, w: &mut World<'_>, ear: &mut dyn Ear, block: &Block<'_>) -> Result<(), EarFault> {
        if block.edges.is_empty() && block.speaking && self.listening {
            self.words(w, &ear.accept(block.pcm)?);
            if w.now - self.began > MAX_SPEECH_S {
                self.out.push(Output::ResetDetector);
                self.end(w, ear)?;
            }
        }
        for edge in block.edges {
            match edge {
                Edge::Start(preroll) => {
                    ear.begin()?;
                    (self.listening, self.paused, self.began) = (true, false, w.now);
                    self.over_task = w.hands.running();
                    self.words(w, &ear.accept(preroll)?);
                }
                Edge::Cancel if self.listening => {
                    self.listening = false;
                    ear.finish()?;
                }
                Edge::End if self.listening => self.end(w, ear)?,
                Edge::Cancel | Edge::End => {}
            }
        }
        Ok(())
    }

    fn end(&mut self, w: &mut World<'_>, ear: &mut dyn Ear) -> Result<(), EarFault> {
        self.listening = false;
        let said = ear.finish()?;
        let said = said.trim();
        self.words(w, said);
        let idle = !self.over_task && !w.hands.running();
        if !self.dictates || !idle || words::blank(said) || words::hold(said) {
            return Ok(());
        }
        if !may_offer(said, w.text) {
            self.alert(strings::NOT_OFFERED); // a link, a path or a secret: never taken over, and never without a word
        } else {
            // `heard` stays empty: the bar never runs such a request by itself.
            self.out.push(Output::Event(Event::Request {
                text: said.to_owned(),
                heard: String::new(),
                submit: false,
                early: false,
            }));
        }
        Ok(())
    }

    /// A holding word pauses at once, as it is heard.
    fn words(&mut self, w: &mut World<'_>, said: &str) {
        if !self.paused && w.hands.running() && words::hold(said) {
            self.paused = w.hands.pause();
        }
    }

    fn alert(&mut self, text: &str) {
        self.out.push(Output::Event(Event::Alert(text.to_owned())));
    }
}
