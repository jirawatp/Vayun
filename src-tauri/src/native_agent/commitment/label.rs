//! Read already supplied role-and-name lines. A price on a product link
//! and a price on an action button have different approval semantics.
use super::{action_word, checkout, cjk, hindi_phrase, hindi_word, thai};
use regex::Regex;
use std::sync::LazyLock;

const ROLES: &[&str] = &[
    "secure text field",
    "menu bar item",
    "full screen button",
    "pop up button",
    "radio button",
    "toggle button",
    "push button",
    "menu button",
    "close button",
    "minimize button",
    "zoom button",
    "menu item",
    "check box",
    "text field",
    "text area",
    "search field",
    "static text",
    "standard window",
];
const NOT_PRESSED: &[&str] = &[
    "text",
    "static text",
    "textfield",
    "text field",
    "text area",
    "search field",
    "secure text field",
    "heading",
    "文本",
    "静态文本",
    "文本栏",
    "文本框",
    "安全文本栏",
    "文本区域",
    "搜索栏",
    "标题",
];
const LISTED: &[&str] = &[
    "row",
    "cell",
    "outline",
    "list",
    "table",
    "link",
    "行",
    "单元格",
    "列表",
    "表格",
    "链接",
];

// Python 3.12's Unicode word characters, unlike regex's \w, exclude marks.
const NONWORD: &str = r"[^[[\pL\pN_]&&\p{Age=15.0}]]";
static TAIL: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(&format!(
        r"(?i),[\s\x1c-\x1f]*(?:(?:Secondary )?Act[iıİ]ons?:|(?:Value|Placeholder|Help|Descr[iıİ]pt[iıİ]on|M[iıİ]n[iıİ]mum|Max[iıİ]mum|Protected|URL|Labels for|Pos[iıİ]t[iıİ]on)(?:{NONWORD}|$))"
    )).unwrap()
});
static STATE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\([^()]*\)|\[[^\[\]]*\]").unwrap());
static LETTERS: LazyLock<Regex> = LazyLock::new(|| {
    // Keep Devanagari vowel marks, virama and nukta attached to the word.
    Regex::new(r"[[[\pL\p{Nl}\p{No}]&&\p{Age=15.0}]\u0900-\u0903\u093a-\u094f\u0951-\u0957\u0962-\u0963]+").unwrap()
});
static PRICE: LazyLock<Regex> = LazyLock::new(|| {
    let code = "(?:USD|EUR|CNY|RMB|JPY|GBP|THB)";
    let digit = r"[\d&&\p{Age=15.0}]";
    // A suffix needs only the final digit of the amount. A currency code
    // there needs a space to have a word boundary after that digit.
    Regex::new(&format!(
        r"(?:[$¥￥€£₩₹฿]|(?:^|{NONWORD}){code}[\s\x1c-\x1f]?){digit}|{digit}[\s\x1c-\x1f]?(?:[€£¥￥₩₹฿]|บาท|元(?:[^素]|$)|円|원|块)|{digit}[\s\x1c-\x1f]{code}(?:{NONWORD}|$)"
    )).unwrap()
});
static CONFIRM: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"(?i)^(?:conf[iıİ]rm(?:s|[iıİ]ng|at[iıİ]on|ar|a|e|er|ez)?|val[iıİ]d(?:er|ez)|bestät[iıİ]g(?:en|e)",
        r"|conferm(?:are|a)|подтверд(?:ить|и|ите)|bevest[iıİ]g(?:en|knop)?|bevest[iıİ]g[iıİ]ng|akkoord|पुष्टि|कन्फर्म)$"
    ))
    .unwrap()
});
static POST: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)^post(?:s|[iıİ]ng)?$").unwrap());

fn label_word(word: &str) -> bool {
    // The Hindi confirmation phrase also starts with a standalone confirmation word.
    action_word(word) || hindi_word(word) || CONFIRM.is_match(word)
}

fn anywhere(text: &str) -> bool {
    cjk(text)
        || thai(text)
        || ["确认", "確認", "确定", "確定", "확인"]
            .iter()
            .any(|s| text.contains(s))
}

fn may_be_risky(label: &str) -> bool {
    // Check the original label before stripping quotes, states and trailing metadata.
    static CHECKOUT_START: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)^оформи").unwrap());
    const STARTS: &[&str] = &[
        "जमा",
        "भुगतान",
        "प्रकाशित",
        "पोस्ट",
        "खाली",
        "डिलीट",
        "सबमिट",
        "ट्रांसफर",
        "ऑर्डर",
        "भेज",
        "हटा",
        "मिटा",
        "चुका",
        "खरीद",
        "ख़रीद",
        "ख़रीद",
    ];
    anywhere(label)
        || PRICE.is_match(label)
        || LETTERS.find_iter(label).any(|part| {
            let word = part.as_str();
            label_word(word) || STARTS.contains(&word) || CHECKOUT_START.is_match(word)
        })
}

fn named_action(name: &str) -> bool {
    // Only initial words can matter beyond four words. Keep the fifth
    // as a length sentinel, even for very long names.
    let words: Vec<_> = LETTERS.find_iter(name).take(5).map(|m| m.as_str()).collect();
    let Some(first) = words.first() else { return false };
    if label_word(first) {
        return true;
    }
    let joined = words.join(" ");
    checkout(&joined, true)
        || hindi_phrase(&joined, words.len() > 4)
        || (words.len() <= 4
            && words
                .iter()
                .skip(1)
                .any(|word| (words.len() <= 2 || !POST.is_match(word)) && label_word(word)))
}

fn pressed(line: &str) -> bool {
    let raw = TAIL.find(line).map_or(line, |tail| &line[..tail.start()]);
    let clean = STATE
        .replace_all(raw, " ")
        .replace(['"', '\x1f'], " ")
        .replace('ſ', "s");
    let words = clean
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_ascii_lowercase();
    if ROLES.contains(&words.as_str()) {
        return false;
    }
    let (role, name) = ROLES
        .iter()
        .find_map(|&r| words.strip_prefix(r)?.strip_prefix(' ').map(|name| (r, name)))
        .unwrap_or_else(|| words.split_once(' ').unwrap_or((&words, "")));
    !name.is_empty()
        && !NOT_PRESSED.contains(&role)
        && (anywhere(name) || (!LISTED.contains(&role) && PRICE.is_match(raw)) || named_action(name))
}

/// OCR provides a visible string without role or state metadata. Also
/// inspect raw wording and prices because brackets can be the actual
/// button name. Never turn a negative match into permission.
pub(in crate::native_agent) fn risky_visual(text: &str) -> bool {
    risky_element(&format!("visual {text}")) || anywhere(text) || PRICE.is_match(text) || named_action(text)
}

pub(in crate::native_agent) fn risky_element(label: &str) -> bool {
    !label.is_empty()
        && may_be_risky(label)
        && label
            .split([
                '\n', '\r', '\x0b', '\x0c', '\x1c', '\x1d', '\x1e', '\u{85}', '\u{2028}', '\u{2029}',
            ])
            .any(pressed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roles_states_and_metadata_do_not_turn_plain_text_into_an_action() {
        for role in NOT_PRESSED {
            assert!(!risky_element(&format!("{role} Delete $5")), "{role}");
        }
        for label in [
            "",
            "button",
            "radio button (+$3)",
            "text FIELD (focused) delete",
            r#"button "OK" [delete] (Send), Value: $4"#,
            "button Next, Secondary Actions: Send",
            "menu item Next, help: delete",
            "button Next, Description: 发送",
            "button Continue, Placeholder: Confirm",
            "link Forgot your password?",
            "button Show पासवर्ड",
            "button Passcode",
        ] {
            assert!(!risky_element(label), "{label}");
        }
        for label in [
            r#"row (clickable) "Delete account""#,
            "menu\tbar  item [open] Submit",
            "static text Delete\r\nbutton Confirm",
            "heading 付款\u{2028}按钮 確定",
            "button Next, ValueAdded Submit",
            "link Buy for $9",
            "button Send_all",
        ] {
            assert!(risky_element(label), "{label}");
        }
    }

    #[test]
    fn action_words_obey_position_and_length_limits() {
        for name in [
            "Post a message to the team",
            "New posts",
            "Yes, delete everything",
            "Click here to submit",
            "ОФОРМИТЕ заказ в этом магазине",
            "जमा करें",
            "अभी प्रकाशित कर दो",
            "ख़रीद लो",
            "पुष्टि करें",
            "कन्फर्म",
            "Sí, eliminar todo",
            "Jetzt Formular absenden",
            "Confermare",
            "BESTÄTIGEN",
            "Bevestigknop",
            "ПОДТВЕРДИТЕ",
            "ยืนยันรายการ",
            "ชำระเงิน",
            "确认",
            "確認",
            "확인",
        ] {
            assert!(risky_element(&format!("button {name}")), "{name}");
        }
        for name in [
            "Read the blog post",
            "Find a post office",
            "Learn how we remove spam",
            "Сейчас оформить заказ",
            "हाँ अभी प्रकाशित कर दो",
            "पोस्ट देखें",
            "Zahlen",
            "Purchaseable",
            "删除线",
            "ผลบวก",
            "กลับ",
        ] {
            assert!(!risky_element(&format!("button {name}")), "{name}");
        }
    }

    #[test]
    fn only_prices_on_pressable_non_listed_elements_count() {
        for code in ["USD", "EUR", "CNY", "RMB", "JPY", "GBP", "THB"] {
            for price in [format!("{code}25"), format!("{code} 25"), format!("25.00 {code}")] {
                assert!(risky_element(&format!("check box Gift wrap (+{price})")));
                assert!(!risky_element(&format!("link Book {price}")));
            }
        }
        for role in LISTED {
            assert!(!risky_element(&format!("{role} Book $20")), "{role}");
            assert!(risky_element(&format!("{role} Book $20\nbutton +€1")), "{role}");
        }
        for price in [
            "US$5",
            "¥30",
            "₩1,000",
            "₹३",
            "๑๐ บาท",
            "5.99 €",
            "30元",
            "30 円",
            "20원",
            "30块",
        ] {
            assert!(risky_element(&format!("radio button Express {price}")), "{price}");
        }
        for other in [
            "US 2024", "3元素", "$", "5$", "5USD", "5 THBX", "XTHB 5", "usd 5", "THB  5",
        ] {
            assert!(!risky_element(&format!("button {other}")), "{other}");
        }
    }
}
