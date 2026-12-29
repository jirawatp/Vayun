//! One request with a window picture. A server that finds it too large gets a
//! smaller one once, and a model that takes none gets the captions instead,
//! once. Every other refusal ends the task with its reason.
use super::super::pictures::{Shown, REFUSED, TAKES_NONE};
use super::*;
use regex::Regex;
use std::sync::LazyLock;

/// How servers say that a model takes no pictures. A picture that is too large, broken or of another
/// format says nothing about the model, so words such as "size" must not match.
static TAKES_NO_PICTURES: LazyLock<Option<Regex>> = LazyLock::new(|| {
    let what = r"[`'\x22]?(image|images|image_url|picture|pictures|vision|multi-?modal)( (input|inputs|content|parts|data|messages))*[`'\x22]?";
    let verb = "(support|accept|process|take)";
    Regex::new(&format!(
        r"(?i)no endpoints found that {verb} (image|vision)|unknown variant .{{0,3}}image|not a (multi-?modal|vision) model|at most 0 image|content.{{0,6}} (value )?must be a string|(does not|doesn't|do not|don't|cannot|can't) {verb} (any )?{what}\s*([^\w\s]|$|(in|for|on|by)\b)|\b(images|image_url|vision|image (input|inputs|content|parts|modality|input modality))( is| are)? (not|only) (supported|enabled|allowed|accepted)"
    ))
    .ok()
});

pub(super) fn takes_none(status: u16, said: &[u8]) -> bool {
    // A server of llama.cpp answers 500 for it.
    matches!(status, 400 | 404 | 415 | 422 | 500 | 501)
        && TAKES_NO_PICTURES
            .as_ref()
            .is_some_and(|pattern| pattern.is_match(&String::from_utf8_lossy(said)))
}

impl Route {
    pub(in crate::native_agent::planner) async fn show(
        &self,
        link: &Link,
        shown: Shown,
        cancelled: &AtomicBool,
    ) -> Result<Turn, &'static str> {
        if interrupted(cancelled) {
            return Err(STOPPED);
        }
        let key = self.permitted(find(self.provider))?;
        let client = link.client_for(key.as_deref())?;
        self.show_with(&client, shown, cancelled, key).await
    }

    pub(super) async fn show_with(
        &self,
        client: &Client,
        mut shown: Shown,
        cancelled: &AtomicBool,
        key: Option<String>,
    ) -> Result<Turn, &'static str> {
        let picture = shown.picture(cancelled)?;
        let sent = picture.size();
        let body = shown.wire(self.provider, &picture)?;
        drop(picture);
        let (mut status, mut said) = match self.post(client, body, cancelled, key.as_deref()).await? {
            Reply::Whole(bytes) => return self.answer(&bytes, protected(key.as_deref()), &shown.expect),
            Reply::Refused(status, said) => (status, said),
        };
        let mut again = shown.spare;
        if status == 413 {
            let Some(picture) = shown.smaller(sent, cancelled)? else {
                return Err(failure::sentence(status, &said));
            };
            let body = shown.wire(self.provider, &picture)?;
            shown.again();
            again = false;
            (status, said) = match self.post(client, body, cancelled, key.as_deref()).await? {
                Reply::Whole(bytes) => return self.answer(&bytes, protected(key.as_deref()), &shown.expect),
                Reply::Refused(status, said) => (status, said),
            };
        }
        if !takes_none(status, &said) {
            return Err(failure::sentence(status, &said));
        }
        shown.refused();
        let Some(captions) = shown.captions.take() else {
            return Err(REFUSED);
        };
        if !again {
            return Err(TAKES_NONE);
        }
        shown.again();
        let expect = match &shown.expect {
            Expect::Picture(seen) => seen.captions(),
            _ => return Err(INVALID),
        };
        self.send(client, captions, &expect, cancelled, key).await
    }
}

#[cfg(test)]
mod tests;
