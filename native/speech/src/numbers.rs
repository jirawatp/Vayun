//! Read back, compare and confirm amounts and identifiers from speech.
//! The session passes NFKC case-folded strings. Display functions also get
//! the original sentence, which can be shown but must never be logged.
use crate::words::{is_digit, is_word};
use std::collections::VecDeque;

const DIGITS: &str = "零〇一幺二两三四五六七八九";
const UNITS: &str = "十百千万";

fn translate(c: char) -> char {
    match c {
        '零' | '〇' => '0',
        '一' | '幺' => '1',
        '二' | '两' => '2',
        '三' => '3',
        '四' => '4',
        '五' => '5',
        '六' => '6',
        '七' => '7',
        '八' => '8',
        '九' => '9',
        '点' => '.',
        '负' => '-',
        other => other,
    }
}

// Called only on at most 16 digits and unit characters. Split at the
// largest unit first. The leading one in 十 and similar forms is implicit.
fn whole(s: &str) -> u128 {
    for (unit, scale) in [('万', 10000), ('千', 1000), ('百', 100), ('十', 10)] {
        if let Some((left, right)) = s.split_once(unit) {
            return whole(if left.is_empty() { "1" } else { left }) * scale + whole(right);
        }
    }
    s.bytes().fold(0, |n, d| n * 10 + u128::from(d - b'0'))
}

fn digit(c: char) -> bool {
    c.is_ascii_digit() || DIGITS.contains(c)
}

fn number_len(s: &str) -> usize {
    let rest = s.strip_prefix(['负', '-']).unwrap_or(s);
    // A comma starts a group only after one to three ASCII digits. Do
    // not swallow the comma between two separate numbers in a correction.
    let initial = rest.bytes().take(3).take_while(u8::is_ascii_digit).count();
    let mut end = initial;
    if initial != 0 {
        while rest
            .as_bytes()
            .get(end..end + 4)
            .is_some_and(|group| group[0] == b',' && group[1..].iter().all(u8::is_ascii_digit))
        {
            end += 4;
        }
    }
    if end == initial {
        end = rest.len()
            - rest
                .trim_start_matches(|c| digit(c) || UNITS.contains(c))
                .len();
    }
    if end == 0 {
        return 0;
    }
    if let Some(fraction) = rest[end..].strip_prefix(['.', '点']) {
        let tail = fraction.trim_start_matches(digit);
        if tail.len() < fraction.len() {
            return s.len() - tail.len();
        }
    }
    s.len() - rest.len() + end
}

fn numbers(text: &str) -> impl Iterator<Item = (usize, &str)> {
    let mut cursor = 0;
    std::iter::from_fn(move || {
        while let Some(c) = text[cursor..].chars().next() {
            let start = cursor;
            if !digit(c) && !UNITS.contains(c) && !matches!(c, '负' | '-') {
                cursor += c.len_utf8();
                continue;
            }
            let len = number_len(&text[start..]);
            if len == 0 {
                cursor += c.len_utf8();
                continue;
            }
            cursor += len;
            let raw = &text[start..cursor];
            if raw != "一" || !text[cursor..].starts_with(['下', '个', '笔', '次']) {
                return Some((start, raw));
            }
        }
        None
    })
}

#[derive(Copy, Clone, PartialEq, Eq)]
enum Field {
    Account,
    Amount,
}

fn field(text: &str) -> Option<Field> {
    const ACCOUNTS: &[&str] = &["账号", "帐号", "账户", "帐户", "卡号", "account", "card"];
    const AMOUNTS: &[&str] = &[
        "金额", "转账", "付款", "支付", "amount", "transfer", "pay", "$", "¥", "€", "£",
    ];
    // finditer consumed each label before considering the next one. A
    // trailing character of 转账 cannot also begin the label 账号.
    let mut tail = text;
    let mut label = None;
    while let Some(c) = tail.chars().next() {
        if let Some(key) = ACCOUNTS.iter().find(|&&key| tail.starts_with(key)) {
            label = Some(Field::Account);
            tail = &tail[key.len()..];
        } else if let Some(key) = AMOUNTS.iter().find(|&&key| tail.starts_with(key)) {
            label = Some(Field::Amount);
            tail = &tail[key.len()..];
        } else {
            tail = &tail[c.len_utf8()..];
        }
    }
    label
}

struct Value {
    label: Option<Field>,
    digits: String,
}

impl Value {
    fn matters(&self) -> bool {
        self.label.is_some() || self.digits.chars().count() >= 3
    }
}

fn values(text: &str) -> impl Iterator<Item = Value> + '_ {
    let mut previous = 0;
    numbers(text).map(move |(start, raw)| {
        let mut label = field(&text[previous..start]);
        previous = start + raw.len();
        if ["元", "块", "美元", "欧元", "人民币"]
            .iter()
            .any(|unit| text[previous..].starts_with(unit))
        {
            label = Some(Field::Amount);
        }
        let mut digits: String = raw.chars().filter(|&c| c != ',').map(translate).collect();
        // Identifiers are exact digit strings, including leading and trailing zeros.
        if label != Some(Field::Account) {
            if digits.contains('.') {
                digits.truncate(digits.trim_end_matches('0').trim_end_matches('.').len());
            }
            let start = usize::from(digits.starts_with('-'));
            let end = digits.find('.').unwrap_or(digits.len());
            let part = &digits[start..end];
            if !part.is_ascii() && part.chars().count() <= 16 {
                let value = whole(part);
                digits.replace_range(start..end, &value.to_string());
            }
        }
        Value { label, digits }
    })
}

fn word(c: char) -> bool {
    c == '_' || is_word(c)
}

fn space(c: char) -> bool {
    c.is_whitespace() || matches!(c, '\u{1c}'..='\u{1f}')
}

pub fn needs_checking(text: &str) -> bool {
    values(text).any(|v| v.matters())
        || text
            .split(|c| !word(c))
            .any(|w| matches!(w, "hundred" | "thousand" | "million" | "billion"))
}

fn display(original: &str, normalized: &str, question: bool) -> String {
    let chinese = original
        .chars()
        .any(|c| matches!(c, '\u{3400}'..='\u{9fff}'));
    let mut heard = String::new();
    for (_, raw) in numbers(normalized) {
        if !heard.is_empty() {
            heard.push_str(if chinese { "、" } else { ", " });
        }
        heard.push_str(raw);
    }
    let original = original.trim_matches(space);
    match (chinese, question) {
        (true, true) => format!("我听到的是{heard}，对吗？"),
        (false, true) if heard.is_empty() => format!("I heard “{original}”. Is that right?"),
        (false, true) => format!("I heard {heard}. Is that right?"),
        (_, false) => {
            let prefix = if chinese { "听到的是" } else { "Heard: " };
            let text = if heard.is_empty() { original } else { &heard };
            format!("{prefix}{text}")
        }
    }
}

pub fn read_back(original: &str, normalized: &str) -> String {
    display(original, normalized, true)
}

pub fn heard_once(original: &str, normalized: &str) -> String {
    display(original, normalized, false)
}

pub fn numbers_conflict(texts: &[&str]) -> bool {
    // Retain the first nonempty label per column. A third source can
    // conflict with the second even if the first supplied no labels.
    let mut reference: Option<Vec<Value>> = None;
    let mut sensitive = false;
    let mut conflict = false;
    for &text in texts {
        let reading: Vec<_> = values(text).collect();
        if reading.is_empty() && field(text).is_none() {
            continue;
        }
        sensitive |= reading.iter().any(Value::matters);
        if let Some(first) = &mut reference {
            conflict |= first.len() != reading.len();
            for (a, b) in first.iter_mut().zip(reading) {
                conflict |= a.digits != b.digits;
                if a.label.is_none() {
                    a.label = b.label;
                } else if b.label.is_some() {
                    conflict |= a.label != b.label;
                }
            }
        } else {
            reference = Some(reading);
        }
        if sensitive && conflict {
            return true;
        }
    }
    false
}

fn number_word(w: &str) -> Option<u8> {
    const SMALL: &[&str] = &[
        "zero",
        "one",
        "two",
        "three",
        "four",
        "five",
        "six",
        "seven",
        "eight",
        "nine",
        "ten",
        "eleven",
        "twelve",
        "thirteen",
        "fourteen",
        "fifteen",
        "sixteen",
        "seventeen",
        "eighteen",
        "nineteen",
    ];
    const TENS: &[&str] = &[
        "twenty", "thirty", "forty", "fifty", "sixty", "seventy", "eighty", "ninety",
    ];
    SMALL
        .iter()
        .position(|&name| w == name)
        .map(|n| n as u8)
        .or_else(|| {
            TENS.iter()
                .position(|&name| w == name)
                .map(|n| (n as u8 + 2) * 10)
        })
}

// Units of ten to shift when a spoken scale follows a group.
fn scale(w: &str) -> Option<usize> {
    match w {
        "hundred" => Some(2),
        "thousand" => Some(3),
        "million" => Some(6),
        _ => None,
    }
}

// Misheard repetitions such as "hundred hundred ..." can exceed machine
// integers. Use decimal places so neither overflow nor saturation can
// make two different amounts compare equal. Zero has no digits.
#[derive(Default)]
struct Decimal(VecDeque<u8>);

impl Decimal {
    fn shift(&mut self, places: usize) {
        if self.0.is_empty() {
            self.0.push_back(1);
        }
        for _ in 0..places {
            self.0.push_front(0);
        }
    }

    fn add(&mut self, digits: impl IntoIterator<Item = u8>) {
        let mut carry = 0;
        let mut i = 0;
        let mut digits = digits.into_iter();
        while let Some(digit) = digits.next().or((carry != 0).then_some(0)) {
            carry += digit;
            if i == self.0.len() {
                self.0.push_back(0);
            }
            carry += self.0[i];
            self.0[i] = carry % 10;
            carry /= 10;
            i += 1;
        }
    }

    fn emit(&mut self, group: &mut Self, out: &mut String) {
        self.add(group.0.drain(..));
        if self.0.is_empty() {
            out.push('0');
        }
        out.extend(self.0.drain(..).rev().map(|n| char::from(b'0' + n)));
    }
}

fn first_word(text: &str) -> &str {
    &text[..text.find(|c| !word(c)).unwrap_or(text.len())]
}

fn after_separator(rest: &str) -> &str {
    let tail = rest.trim_start_matches(|c| space(c) || c == '-');
    if tail.len() != rest.len() && !rest[..rest.len() - tail.len()].contains('-') {
        if let Some(after) = tail.strip_prefix("and") {
            if after.starts_with(space) {
                return after.trim_start_matches(space);
            }
        }
    }
    tail
}

fn spelled(mut text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut total = Decimal::default();
    let mut group = Decimal::default();
    while let Some(start) = text.find(word) {
        out.push_str(&text[..start]);
        text = &text[start..];
        if let Some(tail) = text.strip_prefix("a ") {
            if scale(first_word(tail)).is_some() {
                text = tail;
            }
        }
        let mut last = None;
        let mut next = text;
        loop {
            let w = first_word(next);
            if let Some(places) = scale(w) {
                group.shift(places);
                if places > 2 {
                    total.add(group.0.drain(..));
                }
                last = Some(100);
            } else if let Some(value) = number_word(w) {
                if last.is_some_and(|prev| prev < 100 && (prev < 20 || value == 0 || value >= 10)) {
                    total.emit(&mut group, &mut out);
                    out.push(' ');
                }
                if value != 0 {
                    group.add([value]);
                }
                last = Some(value.max(1));
            } else {
                if last.is_none() {
                    out.push_str(w);
                    text = &next[w.len()..];
                } else {
                    total.emit(&mut group, &mut out);
                }
                break;
            }
            text = &next[w.len()..];
            next = after_separator(text);
            if next.len() == text.len() {
                total.emit(&mut group, &mut out);
                break;
            }
        }
    }
    out.push_str(text);
    out
}

pub fn to_compare(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '+' => out.push_str(" plus "),
            '=' => out.push_str(" equals "),
            '×' => out.push_str(" times "),
            '÷' => out.push_str(" divided by "),
            '%' => out.push_str(" percent "),
            '&' => out.push_str(" and "),
            _ if DIGITS.contains(c) || UNITS.contains(c) => {
                let start = out.len();
                out.push(translate(c));
                for _ in 1..16 {
                    let Some(ch) = chars.next_if(|&n| DIGITS.contains(n) || UNITS.contains(n))
                    else {
                        break;
                    };
                    out.push(translate(ch));
                }
                if !out[start..].is_ascii() {
                    let value = whole(&out[start..]);
                    out.truncate(start);
                    out.push_str(&value.to_string());
                }
            }
            _ => out.push(c),
        }
    }
    spelled(&out)
}

pub fn quote_differs(quote: &str, transcript: &str) -> bool {
    // Numeric tokens never contain NUL. Boundaries prevent 12 matching
    // either 123 or 012 and avoid rescanning long sequences of equal values.
    let digits = |s: &str| {
        let mut tokens = String::from("\0");
        for value in values(&to_compare(s)) {
            tokens.push_str(&value.digits);
            tokens.push('\0');
        }
        tokens
    };
    let said = digits(quote);
    said.len() > 1 && !digits(transcript).contains(&said)
}

fn only(text: &str, all: &[&str], beside: &[&str], sep: &str) -> bool {
    // Longest first, preserving the original order for equal lengths.
    let remains = |vocab: &[&str]| {
        let mut rest = format!("{sep}{text}{sep}");
        for w in vocab {
            rest = rest.replace(&format!("{sep}{w}{sep}"), sep);
        }
        !rest.trim().is_empty()
    };
    !text.is_empty() && !remains(all) && remains(beside)
}

pub fn is_yes(text: &str) -> bool {
    let text = text.replace('’', "'");
    if text.contains(['?', '¿', '؟']) || text.chars().any(is_digit) {
        return false;
    }
    let cjk = |c: char| matches!(c, '\u{3040}'..='\u{30ff}' | '\u{3400}'..='\u{9fff}' | '\u{ac00}'..='\u{d7af}');
    if text.chars().any(cjk) {
        if text.chars().any(|c| !cjk(c) && is_word(c)) {
            return false;
        }
        let words: String = text
            .chars()
            .filter(|&c| cjk(c) && !"啊呀的哦噢".contains(c))
            .collect();
        return only(
            &words,
            &[
                "没问题",
                "可以",
                "确定",
                "允许",
                "同意",
                "确认",
                "批准",
                "確認",
                "確定",
                "允許",
                "好",
                "行",
                "是",
                "对",
                "對",
            ],
            &["好", "行", "是", "对", "對"],
            "",
        );
    }
    // A mixed-language denial must not disappear when extracting English.
    if text.chars().any(|c| !c.is_ascii() && is_word(c)) {
        return false;
    }
    let words = text
        .split(|c: char| !c.is_ascii_lowercase() && c != '\'')
        .filter(|&w| !matches!(w, "" | "please" | "it" | "that" | "just" | "then"))
        .collect::<Vec<_>>()
        .join(" ");
    only(
        &words,
        &[
            "all right",
            "go ahead",
            "allow it",
            "approve",
            "confirm",
            "alright",
            "do it",
            "allow",
            "yeah",
            "okay",
            "sure",
            "fine",
            "yes",
            "yep",
            "ok",
        ],
        &[
            "all right",
            "alright",
            "yeah",
            "okay",
            "sure",
            "fine",
            "yep",
            "ok",
        ],
        " ",
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn amounts_and_identifiers_keep_their_own_precision() {
        assert!(!numbers_conflict(&["转账号10.00", "金额10"]));
        assert!(!numbers_conflict(&[
            "accountransfer 10.00",
            "account 10.00"
        ]));
        assert!(quote_differs("12", "012 123"));
        assert!(!quote_differs("12 12 14", "9 12 12 12 14 15"));
        assert!(!numbers_conflict(&[
            "请看一下金额一百二十点五元",
            "金额120.50元"
        ]));
        assert!(numbers_conflict(&["账号00123", "账号00123.00"]));
        assert!(numbers_conflict(&["account 00123", "account 123"]));
        assert!(!numbers_conflict(&["账户零幺二三", "account 0123"]));
        assert!(!numbers_conflict(&["转账一万零五元", "转账10,005.00元"]));
        assert!(numbers_conflict(&["100", "account 100", "pay 100"]));
        assert!(numbers_conflict(&["金额", "金额10"]));
        assert!(!numbers_conflict(&["open 1", "open 2", ""]));
        assert!(!numbers_conflict(&["pay 10", "generic summary"]));
    }

    #[test]
    fn prompts_keep_original_vocabulary_and_exclude_classifiers() {
        assert_eq!(
            read_back("Pay 1,234.50", "pay 1,234.50"),
            "I heard 1,234.50. Is that right?"
        );
        assert_eq!(
            read_back("请看一下两千元", "请看一下两千元"),
            "我听到的是两千，对吗？"
        );
        assert_eq!(heard_once("Open Mail", "open mail"), "Heard: Open Mail");
        assert!(needs_checking("pay 2"));
        assert!(needs_checking("one billion"));
        assert!(needs_checking("两千"));
        assert!(!needs_checking("第一个文件"));
        assert!(!needs_checking("billionaire 99"));
    }

    #[test]
    fn comparison_keeps_boundaries_and_spoken_digits() {
        assert_eq!(
            to_compare("one hundred and twenty-five plus one two"),
            "125 plus 1 2"
        );
        assert_eq!(to_compare("five five × a million"), "5 5  times  1000000");
        assert_eq!(to_compare("a hundred thousand"), "100000");
        assert_eq!(to_compare("one hundred and one thousand three"), "101003");
        assert_eq!(
            to_compare("one2 two_ zero 一零三 four"),
            "one2 two_ 0 103 4"
        );
        assert_eq!(to_compare("负一百点二"), "负100点2");
        assert_eq!(
            to_compare(&"hundred ".repeat(21)),
            format!("1{} ", "0".repeat(42))
        );
        assert!(quote_differs("12.50", "set it to 1250"));
        assert!(!quote_differs("from one to thirty", "count from 1 to 30"));
        assert!(quote_differs("one, three", "one, two, three"));
    }

    #[test]
    fn only_a_whole_affirmation_confirms_a_readback() {
        for s in ["yes", "yes, go ahead.", "ok yes", "好的，可以", "确认"] {
            assert!(is_yes(s));
        }
        for s in [
            "",
            "ok",
            "yes?",
            "¿yes",
            "yes؟",
            "不可以",
            "yes 1900",
            "yes ไม่",
            "no yes",
            "yes 可以",
            "可以吗",
        ] {
            assert!(!is_yes(s));
        }
    }
}
