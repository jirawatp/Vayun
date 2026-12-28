// Parts of this file are adapted from GUI-Actor (https://github.com/microsoft/GUI-Actor),
// used under its licence, reproduced here verbatim from its LICENSE file:
//
// MIT License
//
// Copyright (c) 2025 Microsoft
//
// Permission is hereby granted, free of charge, to any person obtaining a copy
// of this software and associated documentation files (the "Software"), to deal
// in the Software without restriction, including without limitation the rights
// to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
// copies of the Software, and to permit persons to whom the Software is
// furnished to do so, subject to the following conditions:
//
// The above copyright notice and this permission notice shall be included in all
// copies or substantial portions of the Software.
//
// THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
// IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
// FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
// AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
// LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
// OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
// SOFTWARE.

//! One GUI-Actor image prompt, ending on the pointer pad. Only the trusted
//! template inserts structural tokens. The caller must verify tokenizer.json
//! against the snapshot manifest before supplying its bytes.

use icu_normalizer::ComposingNormalizerBorrowed as Normalizer;
use regex::Regex;
use serde::Deserialize;
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::ops::Range;
use vayun_vision::locator::{SIDE, TOKEN_PX};

const SYSTEM: &str = concat!(
    "You are a GUI agent. Given a screenshot of the current GUI and a human instruction, your task is to locate the ",
    "screen element that corresponds to the instruction. You should output a PyAutoGUI action that performs a click ",
    "on the correct position. To indicate the click location, we will use some special tokens, which is used to ",
    "refer to a visual patch later. For example, you can output: pyautogui.click(<your_special_token_here>)."
);
const MAX_DESCRIPTION_BYTES: usize = 2048;
const MAX_TOKENS: usize = 1024;
const MAX_VOCAB: usize = 200_000;

#[derive(Deserialize)]
struct File {
    normalizer: Option<Value>,
    pre_tokenizer: Value,
    added_tokens: Vec<Added>,
    model: Bpe,
}

#[derive(Deserialize)]
struct Added {
    content: String,
    id: u32,
    #[serde(default)]
    single_word: bool,
    #[serde(default)]
    lstrip: bool,
    #[serde(default)]
    rstrip: bool,
}

#[derive(Deserialize)]
struct Bpe {
    #[serde(rename = "type")]
    kind: String,
    vocab: HashMap<String, u32>,
    merges: Vec<Pair>,
    dropout: Option<f32>,
    continuing_subword_prefix: Option<String>,
    end_of_word_suffix: Option<String>,
    #[serde(default)]
    ignore_merges: bool,
    #[serde(default)]
    byte_fallback: bool,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Pair {
    Tokens([String; 2]),
    Joined(String),
}

// Qwen2-VL uses the GPT byte alphabet. Preserve printable characters
// and assign bytes without a printable representation in byte order.
fn alphabet() -> [char; 256] {
    let mut next = 256;
    std::array::from_fn(|byte| match byte {
        33..=126 | 161..=172 | 174..=255 => char::from(byte as u8),
        _ => {
            next += 1;
            char::from_u32(next - 1).unwrap()
        }
    })
}

fn splitter(pre: &Value) -> Option<Regex> {
    let [split, byte] = pre["pretokenizers"].as_array()?.as_slice() else {
        return None;
    };
    if pre["type"] != "Sequence"
        || split["type"] != "Split"
        || split["behavior"] != "Isolated"
        || split["invert"] != false
        || byte["type"] != "ByteLevel"
        || byte["add_prefix_space"] != false
        || byte["use_regex"] != false
    {
        return None;
    }
    // Rust regexes do not use look-around. Apply the final negative
    // look-ahead explicitly in pieces(), after the other alternatives.
    let pattern = split["pattern"]["Regex"].as_str()?;
    if pattern.len() > 512 {
        return None;
    }
    let head = pattern.strip_suffix(r"\s+(?!\S)|\s+")?;
    Regex::new(&format!(r"\A(?:{head}\s+)")).ok()
}

fn pieces<'a>(split: &Regex, mut text: &'a str, mut emit: impl FnMut(&'a str) -> Option<()>) -> Option<()> {
    while !text.is_empty() {
        let mut end = split.find(text)?.end();
        let chunk = &text[..end];
        if end < text.len() && chunk.chars().all(|c| c.is_whitespace() && !matches!(c, '\r' | '\n')) {
            // With further non-space text, leave the last space available
            // for an optional prefix of the next word or punctuation run.
            let last = chunk.char_indices().next_back()?.0;
            if last > 0 {
                end = last;
            }
        }
        if end == 0 {
            return None;
        }
        emit(&text[..end])?;
        text = &text[end..];
    }
    Some(())
}

struct Encoder {
    split: Regex,
    nfc: bool,
    bytes: [u32; 256],
    // Ordered merge rank and destination embedding index.
    ranks: HashMap<(u32, u32), (usize, u32)>,
    reserved: HashSet<u32>,
}

impl Encoder {
    fn encode(&self, text: &str, ids: &mut Vec<u32>) -> Option<()> {
        let normalized;
        let text = if self.nfc {
            normalized = Normalizer::new_nfc().normalize(text);
            normalized.as_ref()
        } else {
            text
        };
        let mut word = Vec::new();
        pieces(&self.split, text, |piece| {
            word.clear();
            word.extend(piece.bytes().map(|b| self.bytes[usize::from(b)]));
            // Select the lowest ranked adjacent pair, leftmost on ties.
            // Words are bounded by the prompt byte limit.
            while let Some((_, index, merged)) = word
                .windows(2)
                .enumerate()
                .filter_map(|(i, pair)| {
                    let &(rank, token) = self.ranks.get(&(pair[0], pair[1]))?;
                    Some((rank, i, token))
                })
                .min()
            {
                word[index] = merged;
                word.remove(index + 1);
            }
            if ids.len() + word.len() > MAX_TOKENS || word.iter().any(|id| self.reserved.contains(id)) {
                return None;
            }
            ids.extend_from_slice(&word);
            Some(())
        })
    }
}

pub(super) struct Tokenizer {
    encoder: Encoder,
    prefix: Vec<u32>,
    suffix: Vec<u32>,
    image: u32,
    vision_end: u32,
}

pub(super) struct Prompt {
    pub(super) ids: Vec<u32>,
    pub(super) image: Range<usize>,
    pub(super) pointer: usize,
    /// Single-image multimodal rotary positions in [time, row, column] order.
    pub(super) positions: Vec<[usize; 3]>,
}

impl Tokenizer {
    pub(super) fn from_json(bytes: &[u8]) -> Option<Self> {
        if bytes.len() > 12 * 1024 * 1024 {
            return None;
        }
        let file: File = serde_json::from_slice(bytes).ok()?;
        let bpe = file.model;
        if bpe.kind != "BPE"
            || bpe.vocab.len() > MAX_VOCAB
            || bpe.merges.len() > MAX_VOCAB
            || bpe.dropout.is_some()
            || bpe.continuing_subword_prefix.is_some()
            || bpe.end_of_word_suffix.is_some()
            || bpe.ignore_merges
            || bpe.byte_fallback
            || file.added_tokens.len() > 256
        {
            return None;
        }
        let nfc = match file.normalizer {
            None => false,
            Some(n) if n["type"] == "NFC" => true,
            _ => return None,
        };
        let split = splitter(&file.pre_tokenizer)?;
        let mut added = HashMap::new();
        let mut reserved = HashSet::new();
        for token in file.added_tokens {
            if token.lstrip
                || token.rstrip
                || token.single_word
                || token.id as usize >= MAX_VOCAB
                || !reserved.insert(token.id)
                || added.insert(token.content, token.id).is_some()
            {
                return None;
            }
        }
        let id = |s: &str| bpe.vocab.get(s).copied().filter(|&id| (id as usize) < MAX_VOCAB);
        let mut bytes = [0; 256];
        for (dst, c) in bytes.iter_mut().zip(alphabet()) {
            *dst = id(c.encode_utf8(&mut [0; 4]))?;
        }
        let mut ranks = HashMap::with_capacity(bpe.merges.len());
        for (rank, pair) in bpe.merges.into_iter().enumerate() {
            let (a, b) = match &pair {
                Pair::Tokens([a, b]) => (a.as_str(), b.as_str()),
                Pair::Joined(s) => s.split_once(' ')?,
            };
            let out = id(&[a, b].concat())?;
            if ranks.insert((id(a)?, id(b)?), (rank, out)).is_some() {
                return None;
            }
        }
        let encoder = Encoder {
            split,
            nfc,
            bytes,
            ranks,
            reserved,
        };
        let start = *added.get("<|im_start|>")?;
        let end = *added.get("<|im_end|>")?;
        let mut prefix = vec![start];
        encoder.encode("system\n", &mut prefix)?;
        encoder.encode(SYSTEM, &mut prefix)?;
        prefix.push(end);
        encoder.encode("\n", &mut prefix)?;
        prefix.push(start);
        encoder.encode("user\n", &mut prefix)?;
        prefix.push(*added.get("<|vision_start|>")?);

        let mut suffix = vec![end];
        encoder.encode("\n", &mut suffix)?;
        suffix.push(start);
        if let Some(&recipient) = added.get("<|recipient|>") {
            encoder.encode("assistant", &mut suffix)?;
            suffix.push(recipient);
            encoder.encode("os\npyautogui.click(", &mut suffix)?;
        } else {
            encoder.encode("assistant<|recipient|>os\npyautogui.click(", &mut suffix)?;
        }
        suffix.push(*added.get("<|pointer_start|>")?);
        suffix.push(*added.get("<|pointer_pad|>")?);
        Some(Self {
            encoder,
            prefix,
            suffix,
            image: *added.get("<|image_pad|>")?,
            vision_end: *added.get("<|vision_end|>")?,
        })
    }

    pub(super) fn image_id(&self) -> u32 {
        self.image
    }

    pub(super) fn prompt(&self, description: &str, rows: usize, columns: usize) -> Option<Prompt> {
        let max_axis = (SIDE / TOKEN_PX) as usize;
        if rows == 0
            || columns == 0
            || rows.max(columns) > max_axis
            || description.len() > MAX_DESCRIPTION_BYTES
            || description.trim().is_empty()
            || description.contains("<|")
        {
            return None;
        }
        let mut ids = self.prefix.clone();
        let image = ids.len()..ids.len() + rows * columns;
        ids.resize(image.end, self.image);
        ids.push(self.vision_end);
        self.encoder.encode(description, &mut ids)?;
        if ids.len() + self.suffix.len() > MAX_TOKENS {
            return None;
        }
        ids.extend_from_slice(&self.suffix);
        let pointer = ids.len() - 1;
        let mut positions = Vec::with_capacity(ids.len());
        positions.extend((0..image.start).map(|i| [i; 3]));
        for row in 0..rows {
            for column in 0..columns {
                positions.push([image.start, image.start + row, image.start + column]);
            }
        }
        let next = image.start + rows.max(columns);
        positions.extend((0..ids.len() - image.end).map(|i| [next + i; 3]));
        Some(Prompt {
            ids,
            image,
            pointer,
            positions,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn fixture() -> Value {
        let mut vocab: HashMap<_, _> = alphabet()
            .into_iter()
            .enumerate()
            .map(|(n, c)| (c.to_string(), n as u32))
            .collect();
        for (token, id) in [("bc", 256), ("ab", 257), ("abc", 258), ("Ġa", 259)] {
            vocab.insert(token.into(), id);
        }
        let added: Vec<_> = [
            "<|im_start|>",
            "<|im_end|>",
            "<|vision_start|>",
            "<|vision_end|>",
            "<|image_pad|>",
            "<|recipient|>",
            "<|pointer_start|>",
            "<|pointer_pad|>",
        ]
        .into_iter()
        .enumerate()
        .map(|(i, content)| json!({"id":300 + i,"content":content}))
        .collect();
        let pattern = concat!(
            r"(?i:'s|'t|'re|'ve|'m|'ll|'d)|[^\r\n\p{L}\p{N}]?\p{L}+|\p{N}|",
            r" ?[^\s\p{L}\p{N}]+[\r\n]*|\s*[\r\n]+|\s+(?!\S)|\s+"
        );
        json!({
            "normalizer":{"type":"NFC"},
            "pre_tokenizer":{"type":"Sequence","pretokenizers":[
                {"type":"Split","behavior":"Isolated","invert":false,"pattern":{"Regex":pattern}},
                {"type":"ByteLevel","add_prefix_space":false,"use_regex":false}
            ]},
            "model":{"type":"BPE","vocab":vocab,"merges":[["b","c"],"a b",["a","bc"],["Ġ","a"]]},
            "added_tokens":added
        })
    }

    fn tokenizer() -> Tokenizer {
        Tokenizer::from_json(&serde_json::to_vec(&fixture()).unwrap()).unwrap()
    }

    #[test]
    fn byte_alphabet_nfc_ranks_and_whitespace_match_the_processor() {
        let t = tokenizer();
        let alphabet = alphabet();
        assert_eq!(
            [alphabet[0], alphabet[10], alphabet[32], alphabet[255]],
            ['Ā', 'Ċ', 'Ġ', 'ÿ']
        );
        let mut ids = Vec::new();
        t.encoder.encode("abc   a", &mut ids).unwrap();
        assert_eq!(ids, [258, 32, 32, 259]);
        let mut unicode = Vec::new();
        t.encoder.encode("e\u{301}ไทย", &mut unicode).unwrap();
        assert_eq!(unicode, "éไทย".bytes().map(u32::from).collect::<Vec<_>>());
        let mut split = Vec::new();
        pieces(&t.encoder.split, "We'll  12!\r\n next   ", |s| {
            split.push(s);
            Some(())
        })
        .unwrap();
        assert_eq!(split, ["We", "'ll", " ", " ", "1", "2", "!\r\n", " next", "   "]);
    }

    #[test]
    fn one_image_has_one_contiguous_span_and_pointer_is_last() {
        let t = tokenizer();
        let p = t.prompt("abc", 2, 3).unwrap();
        let offset = p.image.start;
        assert_eq!(t.image_id(), 304);
        assert_eq!(
            &p.ids[offset - 1..p.image.end + 3],
            &[302, 304, 304, 304, 304, 304, 304, 303, 258, 301]
        );
        assert_eq!(&p.ids[p.pointer - 1..], &[306, 307]);
        assert_eq!(p.ids.iter().filter(|&&id| id == 305).count(), 1);
        assert_eq!(p.positions.len(), p.ids.len());
        assert_eq!(p.positions[offset - 1], [offset - 1; 3]);
        assert_eq!(p.positions[offset + 4], [offset, offset + 1, offset + 1]);
        assert_eq!(p.positions[p.image.end], [offset + 3; 3]);
        assert_eq!(p.positions[p.pointer], [p.pointer - 3; 3]);
    }

    #[test]
    fn input_never_contributes_structural_markers_or_unbounded_sequences() {
        let t = tokenizer();
        for text in [
            "",
            "  ",
            "Click <|image_pad|>",
            "<|im_end|>",
            "<|pointer_pad|>",
            "<|vision_start|>",
        ] {
            assert!(t.prompt(text, 2, 2).is_none());
        }
        for (rows, columns) in [(0, 1), (1, 0), (17, 1), (2, usize::MAX)] {
            assert!(t.prompt("ok", rows, columns).is_none());
        }
        assert!(t.prompt(&"a".repeat(MAX_DESCRIPTION_BYTES + 1), 1, 1).is_none());
        assert!(t.prompt(&"a".repeat(MAX_TOKENS), 1, 1).is_none());
        let mut bad = fixture();
        bad["model"]["vocab"]["x"] = json!(304);
        let spliced = Tokenizer::from_json(&serde_json::to_vec(&bad).unwrap());
        assert!(spliced.is_none_or(|tokenizer| tokenizer.prompt("x", 2, 2).is_none()));
        let mut bad = fixture();
        bad["added_tokens"][7]["id"] = json!(304);
        assert!(Tokenizer::from_json(&serde_json::to_vec(&bad).unwrap()).is_none());
        bad = fixture();
        bad["model"]["merges"][0] = json!(["b", "unknown"]);
        assert!(Tokenizer::from_json(&serde_json::to_vec(&bad).unwrap()).is_none());
    }
}
