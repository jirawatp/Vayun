//! A task that started on the first words of a sentence hears the rest of it here (`early_speech.py`). Which steps wait
//! until the person has finished is the task model's part.

use crate::strings::fill;

/// This many new words are passed on at once,
const NEW_WORDS: usize = 5;
/// and fewer once the person has said nothing more for this long.
const PAUSE_S: f64 = 0.6;

pub const SPEAKING: &str =
    "The person is still speaking. Their words so far: \"{words}\". Decide on these words alone, whatever you did \
before. If they tell this computer to open or select something that you can see (the last word may be cut off) and it is \
not done, do it now, and do not wait for the rest. If they speak to somebody else, tell of the past, say not to, or name \
no step yet, call listen.";
pub const FINISHED: &str =
    "The person has finished speaking. The whole request: \"{words}\". Do all that it asks for and nothing else, then \
answer. If it only says not to do something, or is meant for another person, open and change nothing: answer in one \
short sentence.";
pub const NOT_YET: &str =
    "Not run: the person is still speaking, and a step that sends, submits, deletes, pays or presses Return waits until \
they finish. Do another useful step, or call listen.";
pub const NUMBER_NOT_YET: &str =
    "Not run: the person is still speaking, and a number they are saying may go on. Enter no digits until they finish. \
Do another useful step, or call listen.";
pub const PLANNED_BEFORE: &str =
    "Not run: it was planned before the person's newest words, which listen just gave you. Decide again with them.";
pub const STARTED: &str =
    "[STARTED EARLY] The person is still speaking, and you get their words as they come. If they ask you for something \
that needs an app or a page, open it now, even though the sentence is cut off: that is all you need to know for the \
first step. If their words say not to, tell of the past, or are meant for another person, do nothing and call listen. \
Take each later step as soon as its words have come; until then call listen. Answer only after listen says that they \
have finished.\n\n";

/// Words that take back, limit or change what was said just before them, in the recognizer's two languages.
const TAKES_BACK: [&str; 41] = [
    "no",
    "nope",
    "nah",
    "not",
    "dont",
    "cant",
    "wont",
    "oops",
    "ignore",
    "or",
    "nein",
    "nicht",
    "sondern",
    "non",
    "pas",
    "wait",
    "hold",
    "actually",
    "instead",
    "rather",
    "sorry",
    "scratch",
    "cancel",
    "stop",
    "never",
    "nevermind",
    "forget",
    "correction",
    "change",
    "mean",
    "meant",
    "make",
    "keep",
    "except",
    "but",
    "only",
    "just",
    "leave",
    "without",
    "skip",
    "unless",
];
const TAKES_BACK_CJK: &str = "不别錯错改换換停等没沒";
const TAKES_BACK_PHRASES: [&str; 5] = ["除了", "算了", "取消", "还是", "還是"];

fn cjk(c: char) -> bool {
    matches!(c, '\u{3040}'..='\u{30ff}' | '\u{3400}'..='\u{9fff}' | '\u{ac00}'..='\u{d7af}')
}

/// The words alone, each Chinese, Japanese or Korean character as one. None for text that cannot be compared.
fn split(text: &str) -> Option<Vec<String>> {
    let text = vayun_speech::normalize::nfkc_casefold(text)?.replace('\u{2019}', "'");
    let mut words: Vec<String> = Vec::new();
    let mut word = String::new();
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        let inner =
            c == '\'' && !word.is_empty() && chars.peek().is_some_and(|&next| next.is_alphanumeric() && !cjk(next));
        if cjk(c) || !(c.is_alphanumeric() || inner) {
            if !word.is_empty() {
                words.push(std::mem::take(&mut word));
            }
            if cjk(c) {
                words.push(c.to_string());
            }
        } else {
            word.push(c);
        }
    }
    if !word.is_empty() {
        words.push(word);
    }
    Some(words)
}

/// Whether text with these words, and only blanks or nothing between them, takes something back.
fn takes_back(text: &str) -> bool {
    let parts: Vec<&str> = text.split(|c: char| !(c.is_alphanumeric() || c == '_')).collect();
    let negated = text.split_whitespace().any(|word| {
        let pieces: Vec<&str> = word.split('\'').collect();
        pieces
            .windows(2)
            .any(|pair| pair[1] == "t" && pair[0].len() > 1 && pair[0].ends_with('n'))
    });
    negated
        || parts.iter().any(|part| TAKES_BACK.contains(part))
        || text.contains(|c| TAKES_BACK_CJK.contains(c))
        || TAKES_BACK_PHRASES.iter().any(|phrase| text.contains(phrase))
}

fn length(text: &str) -> usize {
    split(text).map_or(0, |words| words.len())
}

/// Letter case and blanks aside. Text that cannot be compared is new: the task is told once more, never too little.
fn same(a: &str, b: &str) -> bool {
    if a == b {
        return true;
    }
    let (a, b) = (
        vayun_speech::normalize::nfkc_casefold(a),
        vayun_speech::normalize::nfkc_casefold(b),
    );
    a.zip(b)
        .is_some_and(|(a, b)| a.split_whitespace().eq(b.split_whitespace()))
}

/// One sentence that started a task: words are added until [`SpokenSoFar::finish`] closes it. The task model asks for
/// more with [`SpokenSoFar::more`] until there is something to tell. No Debug: it holds what the person said.
pub struct SpokenSoFar {
    words: String,
    told: String,
    open: bool,
    heard_at: f64,
    /// Nobody has listened yet: a pause after the first words alone is worth a decision too.
    first: bool,
}

/// What a listener gets.
#[derive(Clone, PartialEq, Eq)]
pub enum More {
    Told(String),
    /// Nothing yet. Ask again when words come, or at this time if there is one.
    Wait,
}

impl SpokenSoFar {
    pub fn new(words: &str, now: f64) -> Self {
        Self {
            words: words.to_owned(),
            told: words.to_owned(),
            open: true,
            heard_at: now,
            first: true,
        }
    }

    pub fn words(&self) -> &str {
        &self.words
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    pub fn hear(&mut self, words: &str, now: f64) {
        if self.open && !same(words, &self.words) {
            (self.words, self.heard_at) = (words.to_owned(), now);
        }
    }

    /// The whole sentence. Nothing is heard after it.
    pub fn finish(&mut self, words: &str) {
        (self.words, self.open) = (words.to_owned(), false);
    }

    /// Whether the whole sentence goes on from the words the task was told and takes none of them back. Not when it was
    /// heard differently: another language, for one, whose words for "no" are not known here.
    pub fn only_adds(&self, words: &str) -> bool {
        let (Some(told), Some(whole)) = (split(&self.told), split(words)) else {
            return false;
        };
        let Some((last, before)) = told.split_last() else {
            return false;
        };
        if whole.len() < told.len() {
            return false;
        }
        let at = before.len();
        if whole[..at] != *before || !whole[at].starts_with(last.as_str()) {
            return false;
        }
        // With the last word told when it was cut off: "do", "don't".
        let rest = &whole[at + usize::from(whole[at] == *last)..];
        // Without blanks for Chinese words, which are more than one character.
        ![" ", ""].iter().any(|between| takes_back(&rest.join(between)))
    }

    /// When a listener is to be told, if no word comes before: None is only once one does.
    fn due(&self) -> Option<f64> {
        if !self.open {
            return Some(self.heard_at);
        }
        if same(&self.words, &self.told) && !self.first {
            return None;
        }
        if length(&self.words) >= length(&self.told) + NEW_WORDS {
            return Some(self.heard_at);
        }
        Some(self.heard_at + PAUSE_S)
    }

    /// A few words the task has not been told, a pause after fewer, or the end of the sentence.
    pub fn more(&mut self, now: f64) -> More {
        if self.due().is_none_or(|at| now < at) {
            return More::Wait;
        }
        (self.told, self.first) = (self.words.clone(), false);
        let template = if self.open { SPEAKING } else { FINISHED };
        More::Told(fill(template, &[("words", &self.words)]))
    }
}
