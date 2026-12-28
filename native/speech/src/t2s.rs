//! Compare Chinese voice transcripts with the OpenCC 1.4.2 t2s rules.
//! Only immutable dictionary data is cached. No transcript or decision
//! survives a call and no file is opened at runtime.

use std::sync::OnceLock;

const LIMIT: usize = 64 * 1024;
type Pairs = Vec<(char, char)>;
type Entry = (&'static str, &'static str);

struct Tables {
    compatibility: Pairs,
    characters: Pairs,
    phrases: Vec<Entry>,
}

fn rows(data: &'static str) -> impl Iterator<Item = Option<Entry>> {
    data.lines()
        .skip_while(|line| line.starts_with('#'))
        .map(|line| line.split_once('\t'))
}

fn scalar(text: &str) -> Option<char> {
    let mut chars = text.chars();
    let c = chars.next()?;
    chars.next().is_none().then_some(c)
}

fn single(data: &'static str, count: usize) -> Option<Pairs> {
    let mut result = Vec::with_capacity(count);
    for row in rows(data) {
        let (source, target) = row?;
        let key = scalar(source)?;
        if result.last().is_some_and(|&(previous, _)| previous >= key) {
            return None;
        }
        result.push((key, scalar(target)?));
    }
    (result.len() == count).then_some(result)
}

fn replace(table: &Pairs, ch: char) -> char {
    match table.binary_search_by_key(&ch, |&(key, _)| key) {
        Ok(index) => table[index].1,
        Err(_) => ch,
    }
}

impl Tables {
    fn load() -> Option<Self> {
        let compatibility = single(
            include_str!("../t2s/CJK_Compatibility_Ideographs.tsv"),
            1002,
        )?;
        let mut characters = single(include_str!("../t2s/TSCharacters.tsv"), 4148)?;
        // t2s checks the extension dictionary first. All of its keys
        // occur in the base table, so combine them once before lookup.
        for (key, target) in single(include_str!("../t2s/TSCharactersExt.tsv"), 895)? {
            let index = characters.binary_search_by_key(&key, |&(ch, _)| ch).ok()?;
            characters[index].1 = target;
        }
        let phrases = rows(include_str!("../t2s/TSPhrases.tsv")).collect::<Option<Vec<_>>>()?;
        if phrases.len() != 477
            || phrases.iter().any(|(k, v)| k.is_empty() || v.is_empty())
            || phrases.windows(2).any(|pair| pair[0].0 >= pair[1].0)
        {
            return None;
        }
        Some(Self {
            compatibility,
            characters,
            phrases,
        })
    }

    fn longest(&self, first: char, text: &str) -> Option<Entry> {
        // With lexicographically sorted keys every longer prefix follows
        // the shorter one. Only scan entries with this initial scalar.
        let offset = self
            .phrases
            .partition_point(|&(key, _)| key.chars().next() < Some(first));
        self.phrases[offset..]
            .iter()
            .copied()
            .take_while(|(key, _)| key.starts_with(first))
            .filter(|&(key, _)| text.starts_with(key))
            .last()
    }
}

fn compatibility_char(ch: char) -> bool {
    matches!(ch, '\u{f900}'..='\u{faff}' | '\u{2f800}'..='\u{2fa1f}')
}

/// Apply the normalization dictionary before longest phrase matches,
/// then use the single-character fallback. Never rewrite the user's text.
pub fn simplify(text: &str) -> Option<String> {
    static TABLES: OnceLock<Option<Tables>> = OnceLock::new();
    if text.len() > LIMIT || text.contains('\0') {
        return None;
    }
    if text.is_ascii() || text.chars().all(|ch| ch < '\u{3400}') {
        return Some(text.to_owned());
    }
    let tables = TABLES.get_or_init(Tables::load).as_ref()?;
    let normalized;
    let mut tail = if text.chars().any(compatibility_char) {
        normalized = text
            .chars()
            .map(|ch| replace(&tables.compatibility, ch))
            .collect::<String>();
        normalized.as_str()
    } else {
        text
    };
    let mut output = String::with_capacity(text.len());
    while let Some(ch) = tail.chars().next() {
        if let Some((source, target)) = tables.longest(ch, tail) {
            output.push_str(target);
            tail = &tail[source.len()..];
        } else {
            output.push(replace(&tables.characters, ch));
            tail = &tail[ch.len_utf8()..];
        }
        if output.len() > LIMIT {
            return None;
        }
    }
    Some(output)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matching_preserves_context_and_the_extension_dictionary_has_priority() {
        for (input, expected) in [
            ("", ""),
            ("หยุด！", "หยุด！"),
            ("繼續", "继续"),
            ("乾坤一擲，憑藉", "乾坤一掷，凭借"),
            ("豈", "岂"),
            ("㑮", "𫝈"),
            ("㑮一坏㑮", "𫝈一坯𫝈"),
        ] {
            assert_eq!(simplify(input).as_deref(), Some(expected));
        }
        let tables = Tables::load().unwrap();
        for &(source, target) in &tables.phrases {
            assert_eq!(
                tables.longest(source.chars().next().unwrap(), source),
                Some((source, target))
            );
        }
    }

    #[test]
    fn invalid_or_expanding_input_cannot_overrun_the_comparison_budget() {
        assert_eq!(simplify("繼續\0取消"), None);
        assert_eq!(simplify(&"a".repeat(LIMIT + 1)), None);
        assert_eq!(simplify(&"㑮".repeat(LIMIT / 4)).unwrap().len(), LIMIT);
        assert_eq!(simplify(&"㑮".repeat(LIMIT / 4 + 1)), None);
    }

    #[test]
    fn dictionary_reader_handles_crlf_and_rejects_ambiguous_entries() {
        assert_eq!(single("# source\r\na\tb\r\n", 1), Some(vec![('a', 'b')]));
        for data in [
            "a\tb\na\tc\n",
            "b\tc\na\tb",
            "a\tbc\nb\tc",
            "bad\na\tb",
            "a\tb",
        ] {
            assert!(single(data, 2).is_none());
        }
    }
}
