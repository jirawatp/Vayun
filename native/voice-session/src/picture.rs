//! When a picture of the task's window, or of the idle screen, goes with a sentence.
//!
//! At most one a sentence, only to a provider that takes one, and only while the person's switch for it is on: asked at
//! the start of the sentence and again when it goes. A command kept on this computer never carries one.

use std::hash::{DefaultHasher, Hash, Hasher};

use crate::hands::World;
use crate::output::{size, Field, Output, Send};
use crate::session::Session;
use crate::turn::Picture;

/// One picture at most, as `live_openai_realtime.py` sends it.
const MAX_JPEG: usize = 192 * 1024;

impl Session {
    /// Asks for the picture this sentence may carry. Nothing is sent.
    pub(crate) fn take_picture(&mut self, w: &World<'_>, n: u32) {
        let of_task = w.hands.may_show();
        if self.profile.pictures && (of_task || w.hands.may_show_idle()) {
            self.turns.at(n).picture = Picture::Asked { task: of_task };
            self.push(Output::TakePicture {
                sentence: n,
                task: of_task,
            });
        }
    }

    /// The picture that [`Output::TakePicture`] asked for, or None when there is none: that never fails a sentence.
    pub fn picture(&mut self, w: &mut World<'_>, sentence: u32, jpeg: Option<Vec<u8>>) {
        self.at(w);
        let turn = self.turns.get(sentence);
        let open = self.turn == Some(sentence) && !turn.spoken;
        if let (Picture::Asked { task }, true) = (&turn.picture, open) {
            let task = *task;
            self.turns.at(sentence).picture = match jpeg {
                Some(jpeg) if !jpeg.is_empty() && jpeg.len() <= MAX_JPEG => Picture::Here { task, jpeg },
                _ => Picture::None,
            };
            self.offer_picture(w, sentence);
        }
        self.settle(w);
    }

    /// Sends it while the model has this sentence's audio and it goes on: never after its end.
    pub(crate) fn offer_picture(&mut self, w: &World<'_>, n: u32) {
        let link = self.link;
        let turn = self.turns.at(n);
        let open = !turn.local && !turn.withheld && !turn.spoken && self.turn == Some(n);
        let same_task = turn.task_epoch == self.epoch;
        if !open || link.is_none() || turn.link != link || !matches!(turn.picture, Picture::Here { .. }) {
            return;
        }
        let Picture::Here { task, jpeg } = std::mem::take(&mut turn.picture) else {
            return;
        };
        // The switch it was taken under must still allow it: the whole screen never goes as the task's window, nor the
        // task's window once the task ended, also when another one began.
        let allowed = if task {
            same_task && w.hands.may_show()
        } else {
            w.hands.may_show_idle()
        };
        if !allowed {
            return;
        }
        let mut hasher = DefaultHasher::new();
        jpeg.hash(&mut hasher);
        let hash = hasher.finish();
        if self.last_frame.replace(hash) == Some(hash) {
            return; // the model has seen this one
        }
        self.mark(
            "live_picture",
            vec![
                ("turn", Field::Count(n.into())),
                ("bytes", size(jpeg.len())),
                ("task", Field::Flag(task)),
            ],
        );
        self.send(Send::Frame { task, jpeg });
    }
}
