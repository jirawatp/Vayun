// Copyright (c) Huawei Technologies Co., Ltd. 2026. All rights reserved.
// Ported to Rust and changed by Vayun from the openJiuwen computer-use Windows driver
// (https://github.com/openJiuwen-ai/computer-use, commit a42ba925ad758566959737faf4af3d5f4f3e957c,
// os_adapter/windows/Sources/Control/NativeText.cs, Sources/Control/NativeDesktopKeyboard.cs, Sources/Contracts/NativeGlobalInput.cs). Licensed under the Apache License, Version 2.0. See LICENSE.
//! Keys and text for the field that has the keyboard focus. The field is the
//! one from the preparation. Another one is never typed into.
use super::{
    exactly,
    eyes::{Eyes, Reader},
    keys::Chord,
    send::{Event, Hands},
    Act,
};
use crate::desktop_driver::{
    request::Request,
    session::Context,
    wire::{text, Code, Failure, Result},
};
use serde_json::{Map, Value};
use std::time::Duration;

/// Some apps drop characters that arrive faster.
const PACE: Duration = Duration::from_millis(10);
/// What the checks and a late timer add to each pause. Only decides whether
/// typing begins at all.
const CHECKS: Duration = Duration::from_millis(1);
/// UTF-16 units. More would not fit in the time of any request.
const LONGEST: usize = 4096;

pub(super) struct Key {
    chord: Chord,
    reader: Reader,
}

impl Key {
    pub(super) fn begin(cx: &Context, eyes: &Eyes, parameters: &Map<String, Value>, request: &Request) -> Result<Self> {
        exactly(parameters, &["key"])?;
        let chord = Chord::parse(text(parameters, "key")?)?;
        let key = Self {
            chord,
            reader: eyes.reader(&cx.windows)?,
        };
        key.ready(eyes, request)?;
        Ok(key)
    }

    fn ready(&self, eyes: &Eyes, request: &Request) -> Result<()> {
        eyes.listening(request, &self.reader, false)?;
        // A second press of a key the person holds would end their press.
        eyes.not_held(self.chord.key())?;
        match self.chord.types() {
            true => eyes.takes_text(&self.reader, false),
            false => Ok(()),
        }
    }
}

impl Act for Key {
    fn run(&mut self, _: &mut Context, eyes: &Eyes, hands: &mut Hands, request: &Request) -> Result<()> {
        self.ready(eyes, request)?;
        hands.send(request, &self.chord.events())?;
        hands.complete();
        request.check()
    }
}

pub(super) struct Insert {
    text: String,
    reader: Reader,
}

impl Insert {
    pub(super) fn begin(cx: &Context, eyes: &Eyes, parameters: &Map<String, Value>, request: &Request) -> Result<Self> {
        exactly(parameters, &["text"])?;
        let text = parameters["text"]
            .as_str()
            .filter(|text| typable(text))
            .ok_or(Failure::invalid("the text is empty, too long or not plain text"))?;
        let insert = Self {
            text: text.to_owned(),
            reader: eyes.reader(&cx.windows)?,
        };
        insert.ready(eyes, request, false)?;
        Ok(insert)
    }

    fn ready(&self, eyes: &Eyes, request: &Request, begun: bool) -> Result<()> {
        eyes.listening(request, &self.reader, begun)?;
        eyes.takes_text(&self.reader, true)
    }
}

/// JSON text never holds half a surrogate pair. A line break is Return.
fn typable(text: &str) -> bool {
    let plain = |c: char| matches!(c, '\r' | '\n') || !(c.is_control() || matches!(c, '\u{2028}' | '\u{2029}'));
    !text.is_empty() && text.encode_utf16().count() <= LONGEST && text.chars().all(plain)
}

/// One character. Both halves of a pair go in one batch: an app that got only
/// the first would show nonsense.
fn character(c: char) -> Vec<Event> {
    c.encode_utf16(&mut [0; 2])
        .iter()
        .flat_map(|unit| [true, false].map(|down| Event::Unit { unit: *unit, down }))
        .collect()
}

impl Act for Insert {
    fn run(&mut self, _: &mut Context, eyes: &Eyes, hands: &mut Hands, request: &Request) -> Result<()> {
        let pauses = u32::try_from(self.text.chars().count().saturating_sub(1)).unwrap_or(u32::MAX);
        if (PACE + CHECKS).saturating_mul(pauses) >= request.remaining() {
            request.check()?;
            return Err(Failure::new(
                Code::InputUnavailable,
                "the text is too long for the time that is left",
            ));
        }
        for (n, c) in self.text.chars().enumerate() {
            if n > 0 {
                request.wait(PACE)?;
            }
            self.ready(eyes, request, n > 0)?;
            hands.send(request, &character(c))?;
        }
        hands.complete();
        request.check()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_character_outside_the_basic_plane_is_one_batch() {
        let unit = |unit| [Event::Unit { unit, down: true }, Event::Unit { unit, down: false }];
        assert_eq!(character('a'), unit(0x61));
        assert_eq!(character('\u{e01}'), unit(0xe01));
        assert_eq!(character('\r'), unit(13));
        assert_eq!(character('\u{1f600}'), [unit(0xd83d), unit(0xde00)].concat());
    }

    #[test]
    fn only_plain_text_of_a_bounded_length_can_be_typed() {
        for text in [
            " ",
            "a\r\nb",
            "\u{e2a}\u{e27}\u{e31}\u{e2a}",
            "\u{1f469}\u{200d}\u{1f4bb}",
            &"x".repeat(LONGEST),
        ] {
            assert!(typable(text), "{text:?}");
        }
        for text in [
            "",
            "\t",
            "a\u{1b}",
            "\u{7f}",
            "\u{85}",
            "\u{2028}",
            "a\u{2029}",
            "\0",
            &"x".repeat(LONGEST + 1),
        ] {
            assert!(!typable(text), "{text:?}");
        }
    }
}
