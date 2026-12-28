// Copyright (c) Huawei Technologies Co., Ltd. 2026. All rights reserved.
// Ported to Rust and changed by Vayun from the openJiuwen computer-use Windows driver
// (https://github.com/openJiuwen-ai/computer-use, commit a42ba925ad758566959737faf4af3d5f4f3e957c,
// os_adapter/windows/Sources/Control/NativeKeyboard.cs, Sources/Contracts/NativeKeyboardPorts.cs). Licensed under the Apache License, Version 2.0. See LICENSE.
//! Key names. The whole grammar of the C# driver: a key, or up to four
//! different modifiers and a key, joined by `+`. Names are case-sensitive.
use super::send::Event;
use crate::desktop_driver::wire::{Failure, Result};

const MODIFIERS: [(&str, u16); 4] = [("ctrl", 17), ("shift", 16), ("alt", 18), ("super", 91)];

const NAMED: [(&str, u16); 27] = [
    ("Return", 13),
    ("Tab", 9),
    ("Escape", 27),
    ("BackSpace", 8),
    ("Delete", 46),
    ("Insert", 45),
    ("Apps", 93),
    ("space", 32),
    ("Left", 37),
    ("Up", 38),
    ("Right", 39),
    ("Down", 40),
    ("Home", 36),
    ("End", 35),
    ("Page_Up", 33),
    ("Page_Down", 34),
    ("-", 0xbd),
    ("=", 0xbb),
    ("[", 0xdb),
    ("]", 0xdd),
    ("\\", 0xdc),
    (";", 0xba),
    ("'", 0xde),
    (",", 0xbc),
    (".", 0xbe),
    ("/", 0xbf),
    ("`", 0xc0),
];

/// Longer than any name this grammar allows.
const LONGEST: usize = 128;

#[derive(Debug, PartialEq, Eq)]
pub(super) struct Chord {
    modifiers: Vec<u16>,
    key: u16,
}

fn find(names: &[(&str, u16)], name: &str) -> Option<u16> {
    names.iter().find(|(known, _)| *known == name).map(|(_, code)| *code)
}

/// `F1` to `F24`, not `F01`.
fn function(name: &str) -> Option<u16> {
    let digits = name.strip_prefix('F')?;
    let n: u16 = digits.parse().ok()?;
    ((1..=24).contains(&n) && digits == n.to_string()).then_some(111 + n)
}

fn code(name: &str) -> Option<u16> {
    match name.as_bytes() {
        [letter @ b'a'..=b'z'] => Some(u16::from(letter.to_ascii_uppercase())),
        [digit @ b'0'..=b'9'] => Some(u16::from(*digit)),
        _ => find(&NAMED, name).or_else(|| function(name)),
    }
}

impl Chord {
    pub(super) fn parse(name: &str) -> Result<Self> {
        const UNKNOWN: Failure = Failure::invalid("this key is not supported");
        if name.len() > LONGEST {
            return Err(UNKNOWN);
        }
        let mut parts: Vec<&str> = name.split('+').collect();
        let last = parts.pop().ok_or(UNKNOWN)?;
        let mut modifiers = Vec::with_capacity(4);
        for part in &parts {
            let modifier = find(&MODIFIERS, part).ok_or(UNKNOWN)?;
            if modifiers.contains(&modifier) {
                return Err(UNKNOWN);
            }
            modifiers.push(modifier);
        }
        // A modifier is a key of its own only when it stands alone.
        let key = match find(&MODIFIERS, last) {
            Some(modifier) if parts.is_empty() => modifier,
            Some(_) => return Err(UNKNOWN),
            None => code(last).ok_or(UNKNOWN)?,
        };
        Ok(Self { modifiers, key })
    }

    pub(super) fn key(&self) -> u16 {
        self.key
    }

    /// Modifiers down, key down, key up, modifiers up in reverse.
    pub(super) fn events(&self) -> Vec<Event> {
        let press = |code: &u16| Event::Key {
            code: *code,
            down: true,
        };
        let lift = |code: &u16| Event::Key {
            code: *code,
            down: false,
        };
        let mut events: Vec<_> = self.modifiers.iter().chain([&self.key]).map(press).collect();
        events.extend([&self.key].into_iter().chain(self.modifiers.iter().rev()).map(lift));
        events
    }

    /// It puts text into a field: a character, or what was copied before.
    pub(super) fn types(&self) -> bool {
        let with = |code: u16| self.modifiers.contains(&code);
        // Ctrl and Alt together are AltGr, which types characters.
        let command = with(91) || with(17) != with(18);
        match self.key {
            0x56 if self.modifiers == [17] => true,
            45 => self.modifiers == [16],
            32 | 0x30..=0x5a | 0xba..=0xde => !command,
            _ => false,
        }
    }
}

/// The keys that exist twice on a keyboard. Without the mark Windows takes
/// them for the number pad, and Shift with an arrow would not select.
pub(super) const fn extended(code: u16) -> bool {
    matches!(code, 33..=46 | 91 | 93)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn codes(name: &str) -> Vec<(u16, bool)> {
        let event = |event| match event {
            Event::Key { code, down } => (code, down),
            _ => panic!("not a key"),
        };
        Chord::parse(name).unwrap().events().into_iter().map(event).collect()
    }

    /// WindowKeyboardTests.cs, and every name the client can send.
    #[test]
    fn every_name_has_its_code() {
        let single = |name: &str, code: u16| {
            assert_eq!(codes(name), [(code, true), (code, false)], "{name}");
        };
        for (name, code) in [
            ("ctrl", 17),
            ("shift", 16),
            ("alt", 18),
            ("super", 91),
            ("F1", 112),
            ("F24", 135),
        ] {
            single(name, code);
        }
        single("Insert", 45);
        single("Return", 13);
        single("Page_Down", 34);
        for (name, code) in NAMED {
            single(name, code);
        }
        for (n, letter) in ('a'..='z').enumerate() {
            single(&letter.to_string(), 0x41 + n as u16);
        }
        for digit in 0..10u16 {
            single(&digit.to_string(), 0x30 + digit);
        }
    }

    #[test]
    fn modifiers_keep_their_order_and_come_up_in_reverse() {
        assert_eq!(codes("ctrl+v"), [(17, true), (86, true), (86, false), (17, false)]);
        let all = codes("super+ctrl+alt+shift+Left");
        let down: Vec<_> = all[..5].iter().map(|(code, _)| *code).collect();
        let up: Vec<_> = all[5..].iter().rev().map(|(code, _)| *code).collect();
        assert_eq!(down, [91, 17, 18, 16, 37]);
        assert_eq!(down, up);
        assert!(all[..5].iter().all(|(_, down)| *down) && all[5..].iter().all(|(_, down)| !*down));
        assert_eq!(codes("shift+ctrl+a")[0].0, 16);
    }

    #[test]
    fn anything_else_is_refused() {
        let long = "ctrl+".repeat(40) + "a";
        for name in [
            "",
            " ",
            "+",
            "a+",
            "+a",
            "ctrl+",
            "ctrl+ctrl+a",
            "ctrl+shift",
            "shift+ctrl",
            "a+b",
            "a+ctrl",
            "A",
            "Ctrl+a",
            "return",
            "enter",
            "Enter",
            "esc",
            "F0",
            "F25",
            "F01",
            "F1 ",
            "f5",
            "F",
            "F+",
            "F99999",
            "win",
            "cmd+a",
            "ab",
            "\u{e01}",
            "\u{e9}",
            "!",
            "ctrl++",
            " a",
            "ctrl +a",
            "Delete\0",
            &long,
        ] {
            assert!(Chord::parse(name).is_err(), "{name:?}");
        }
    }

    #[test]
    fn the_navigation_keys_are_marked_as_such() {
        for name in ["Left", "Home", "Page_Up", "Insert", "Delete", "super", "Apps"] {
            assert!(extended(Chord::parse(name).unwrap().key()), "{name}");
        }
        for name in ["Return", "space", "a", "ctrl", "F5", "-"] {
            assert!(!extended(Chord::parse(name).unwrap().key()), "{name}");
        }
    }

    #[test]
    fn typing_and_pasting_differ_from_commands() {
        for name in [
            "a",
            "shift+a",
            "7",
            "space",
            ".",
            "`",
            "ctrl+v",
            "shift+Insert",
            "ctrl+alt+e",
        ] {
            assert!(Chord::parse(name).unwrap().types(), "{name}");
        }
        for name in [
            "Return",
            "Tab",
            "Escape",
            "BackSpace",
            "ctrl+a",
            "alt+a",
            "super+v",
            "F5",
            "Insert",
            "shift",
        ] {
            assert!(!Chord::parse(name).unwrap().types(), "{name}");
        }
    }
}
