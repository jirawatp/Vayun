//! A request that voice sends before its sentence is over. Python's task model
//! hears the words as they are said. Here the task only shows "thinking" and
//! gets this PC ready: until the bar passes on the whole sentence nothing is
//! asked, looked at or sent. Then the request begins like a typed one, with
//! every check of it.
use super::*;

/// The request as it came, until the rest of its sentence is here.
pub(super) struct Sentence {
    message: Value,
    /// The mode that it was said under. One chosen meanwhile is for the next task.
    mode: String,
    /// What only the command right after the last turn may use.
    follow_mode: bool,
    follow_apart: bool,
    #[cfg(all(windows, feature = "native-runtime"))]
    completed: Option<cloud_bar::Completion>,
    /// What the person typed meanwhile. It is no part of the sentence.
    changes: Vec<Value>,
}

/// A request that begins with its whole sentence. The overlay and voice know
/// its task already.
pub(super) struct Heard {
    epoch: u64,
    changes: Vec<Value>,
}

impl Task {
    fn sentence(&mut self) -> Option<&mut Sentence> {
        match self.deferred.as_deref_mut() {
            Some(hold::Deferred::Sentence(sentence)) => Some(sentence),
            _ => None,
        }
    }

    /// A pause drops what waits for its end, but never the words of the person.
    pub(super) fn keep_sentence(&mut self) -> Option<Box<hold::Deferred>> {
        self.deferred
            .take_if(|work| matches!(work.as_ref(), hold::Deferred::Sentence(_)))
    }
}

impl<F: Fn(String)> Engine<F> {
    /// Words of an unfinished sentence, from the bar of this PC.
    pub(super) fn is_early(&self, msg: &Value) -> bool {
        self.local_bar.is_some()
            && msg["early"] == true
            && msg["dir"] == "command"
            && (msg["type"] == "start" || (msg["type"] == "follow_up" && msg["steer"] != true))
    }

    // Only a planner of the bar whose words voice may know can compare the
    // sentence with its first words, and take changes at all.
    fn waits_for_sentences(&self, msg: &Value) -> bool {
        #[cfg(all(windows, feature = "native-runtime"))]
        if self.locator_click || self.locator_watch || super::super::locator::marked(msg) {
            return false;
        }
        let _ = msg;
        self.takes_changes() && self.words_may_leave()
    }

    /// Without a conversation that says how the sentence ends, the request is
    /// taken back. Voice then sends it again as a whole.
    pub(super) fn begin_early(&mut self, mut message: Value, cancelled: &Arc<AtomicBool>) {
        let sentence = Sentence {
            mode: self.mode.clone(),
            follow_mode: std::mem::take(&mut self.follow_mode),
            follow_apart: std::mem::take(&mut self.follow_apart),
            #[cfg(all(windows, feature = "native-runtime"))]
            completed: self.completed.take(),
            changes: Vec::new(),
            message: {
                if let Some(fields) = message.as_object_mut() {
                    fields.remove("early");
                }
                message
            },
        };
        let msg = &sentence.message;
        let Some(id) = field(msg, "task", 256) else { return };
        let mode = match msg["type"] == "follow_up" {
            true => self.mode.as_str(),
            false => msg["mode"].as_str().unwrap_or_default(),
        };
        let mut task = Task::new(id, mode, Route::PlannerConsent(String::new(), None), None);
        task.apart = self.starts_apart(msg, sentence.follow_apart);
        let words = msg["text"].as_str().unwrap_or_default().trim();
        if !self.waits_for_sentences(msg) {
            return self.take_back(&task);
        }
        self.simple(&task, "thinking");
        if !self.controls.begin_sentence(id, words) {
            return self.take_back(&task);
        }
        self.say_model(&task);
        task.deferred = Some(Box::new(hold::Deferred::Sentence(Box::new(sentence))));
        self.warm_up(&task, cancelled);
        self.task = Some(task);
    }

    fn take_back(&self, task: &Task) {
        self.event(task, "stopped", json!({"withdrawn":true}));
    }

    // Start the driver of an ordinary task. It is asked for no window, and a
    // failure is told by the step that needs it.
    fn warm_up(&mut self, task: &Task, cancelled: &Arc<AtomicBool>) {
        if task.mode == "act" && self.desktop.is_none() && !self.background_planner() {
            self.desktop = (self.warm)(&self.invocation.cwd, self.door, cancelled);
        }
    }

    /// A command for a task that waits for the rest of its sentence. `None`
    /// leaves it to the rules of every task, else whether the task goes on.
    pub(super) fn while_said(&mut self, task: &mut Task, msg: &Value) -> Option<bool> {
        let kind = msg["type"].as_str()?;
        task.sentence()?;
        match kind {
            "follow_up" if msg["steer"] == true => Some(self.said(task, msg)),
            // The task would run under other rules than it was said under.
            "private_mode" => Some(self.no_request(task)),
            "input_settings" if msg["background"] == true => Some(self.no_request(task)),
            _ => None,
        }
    }

    /// A stop in the middle of the sentence. The bar shows the words it had as a stopped request, and the next one can
    /// go on from them as from any other.
    pub(super) fn keep_words(&mut self, task: &mut Task) {
        let Some(hold::Deferred::Sentence(sentence)) = task.keep_sentence().map(|work| *work) else {
            return;
        };
        let earlier = self.seat.take(&self.invocation, &sentence.message);
        let words = sentence.message["text"].as_str().unwrap_or_default().trim();
        let same = |text: &str| self.scrubber.text(text) == text;
        if same(words) {
            task.route = Route::PlannerConsent(words.to_owned(), None);
            task.earlier = earlier.filter(|earlier| earlier.clean(same)).map(Box::new);
        }
    }

    fn no_request(&mut self, task: &mut Task) -> bool {
        self.clear(task, "stopped", "Stopped.");
        self.take_back(task);
        false
    }

    // The bar passes on the whole sentence like a change of the task. Any
    // other words are a change that was typed, and wait for the sentence.
    fn said(&mut self, task: &mut Task, msg: &Value) -> bool {
        let words = &msg["text"];
        if words.as_str().is_some_and(|text| self.controls.is_whole(text)) {
            self.whole(task, msg);
            return true;
        }
        let fits = self.is_change(msg);
        let taken = task.sentence().is_some_and(|sentence| {
            let taken = fits && sentence.changes.len() < usize::from(steering::CHANGES);
            if taken {
                sentence.changes.push(msg.clone());
            }
            taken
        });
        self.steered(task, words, taken);
        taken || self.pause_for_review(task, steering::NOT_APPLIED)
    }

    fn whole(&mut self, task: &mut Task, msg: &Value) {
        // The saved notes were chosen by the first words. `begin` checks these
        // and says what is wrong with them, as it does for a typed request.
        let mut bare = msg.clone();
        let mut chosen = Vec::new();
        if let Some(fields) = bare.as_object_mut() {
            for key in ["notes", "front_app"] {
                chosen.push((key, fields.remove(key)));
            }
        }
        let taken = self.instructs(&bare).is_some();
        if let (true, Some(sentence)) = (taken, task.sentence()) {
            sentence.message["text"] = msg["text"].clone();
            if let Some(fields) = sentence.message.as_object_mut() {
                for (key, value) in chosen {
                    match value {
                        Some(value) => fields.insert(key.into(), value),
                        None => fields.remove(key),
                    };
                }
            }
        }
        if !taken {
            // Voice takes the task back then.
            return self.steered(task, &msg["text"], false);
        }
        self.controls.steered(msg["text"].as_str().unwrap_or_default(), true);
        // The overlay shows it as the request, so the question that comes next
        // is read beside the very words it is about.
        self.event(task, "steer", json!({"state":"taken","whole":true}));
        // `settle` begins it, now or when nobody holds the task any more.
        self.controls.sentence_over();
    }

    /// Nobody holds the task any more. False: it began anew, or is over.
    pub(super) fn sentence_ends(
        &mut self,
        task: &mut Task,
        sentence: Box<Sentence>,
        cancelled: &Arc<AtomicBool>,
    ) -> bool {
        // A control that cut this is next in the mailbox.
        if self.controls.gated() || interrupted(cancelled) {
            task.deferred = Some(Box::new(hold::Deferred::Sentence(sentence)));
            return true;
        }
        self.mode = sentence.mode;
        self.follow_mode = sentence.follow_mode;
        self.follow_apart = sentence.follow_apart;
        #[cfg(all(windows, feature = "native-runtime"))]
        {
            self.completed = sentence.completed;
        }
        self.heard = Some(Heard {
            epoch: task.epoch,
            changes: sentence.changes,
        });
        self.begin(sentence.message, cancelled);
        self.heard = None;
        false
    }

    /// The task was admitted. The overlay and voice hear of it once.
    pub(super) fn announce(&mut self, task: &mut Task, request: &Value) {
        if let Some(heard) = &self.heard {
            task.epoch = heard.epoch;
            self.controls.profile(self.words_may_leave(), self.steerable(task));
            return;
        }
        self.simple(task, "thinking");
        self.say_model(task);
        self.tell_voice(task, request);
    }

    /// The first question, for the request with what was typed while it was said.
    pub(super) fn first_question(&mut self, task: &mut Task) -> bool {
        let changes = self.heard.as_mut().map(|heard| std::mem::take(&mut heard.changes));
        for change in changes.into_iter().flatten() {
            let words = change["text"].clone();
            if self.amend(task, change).is_none() {
                self.steered(task, &words, false);
                return self.pause_for_review(task, steering::NOT_APPLIED);
            }
            task.log.steered(words.as_str().unwrap_or_default());
        }
        self.consent(task)
    }
}
