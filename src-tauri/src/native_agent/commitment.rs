//! The title and code checks from bridge/openskydive_bridge/gate.py.
//! These words can flag an action for review. Their absence never grants permission.
#[cfg(test)]
mod fixtures;
#[cfg(any(windows, test))]
pub(super) mod label;

use regex::{Regex, RegexBuilder};
use std::sync::LazyLock;

// Python 3.12 uses Unicode 15.0 letters, numbers and underscore for \w.
// Rust regex's \w would also join combining marks and connector punctuation.
static WORDS: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"[[\pL\pN_]&&\p{Age=15.0}]+").expect("Python word characters"));

/// Whether words on the screen or in the title of a step speak of something
/// that commits the person. For a stricter check only, never for permission.
#[cfg(any(windows, test))]
pub(crate) fn commits(text: &str) -> bool {
    risky_words(text) || label::risky_visual(text)
}

pub(super) fn word_char(c: char) -> bool {
    if c.is_ascii() {
        c.is_ascii_alphanumeric() || c == '_'
    } else {
        WORDS.is_match(c.encode_utf8(&mut [0; 4]))
    }
}

// Full words shared with labels. Keep password and passcode separate, since
// a password field's label by itself is not a request to type a password.
fn action_word(word: &str) -> bool {
    static ACTION: LazyLock<Regex> = LazyLock::new(|| {
        // Python IGNORECASE joins dotted and dotless I with i. Unicode
        // simple folding already covers long s, Kelvin sign and Cyrillic.
        let verbs = concat!(
            r"\A(?:send(?:s|ing)?|delet(?:e|es|ing)|remov(?:e|es|ing)|eras(?:e|es|ing)|empt(?:y|ies|ying)",
            r"|pay(?:s|ing)?|purchas(?:e|es|ing)|buy(?:s|ing)?|submit(?:s|ting)?|transfer(?:s|ring)?",
            r"|publish(?:es|ing)?|post(?:s|ing)?|expedit(?:e|es|ing)|checkout|subscrib(?:e|es|ing)",
            r"|env(?:i|í)(?:ar|a|e|o|as|ad|en)|mand(?:ar|a|e)|pag(?:ar|a|ue|o)|elimin(?:ar|a|e)|borr(?:ar|a|e)",
            r"|compr(?:ar|a|e)|transferir|transfiere|public(?:ar|a|ue)",
            r"|envoy(?:er|ez)|envoie|soumet(?:tre|tez|s)?|pa(?:yer|yez|ye|ie)|supprim(?:er|ez|e)|effac(?:er|ez|e)",
            r"|achet(?:er|ez)|achète|publi(?:er|ez|e)|virement|transférer",
            r"|(?:ab)?send(?:en|e)|(?:ab)?schick(?:en|e)|einreichen|übermitteln|bezahl(?:en|e)|lösch(?:en|e)",
            r"|entfern(?:en|e)|kauf(?:en|e)|veröffentlich(?:en|e)|überweis(?:en|e)",
            r"|submet(?:er|a|e)|exclu(?:ir|a|i)|apag(?:ar|a|ue)|delet(?:ar|a)|envie",
            r"|invi(?:are|a|i)|sped(?:ire|isci)|pag(?:are|ate)|cancell(?:are|a)|acquist(?:are|a)|compr(?:are)",
            r"|pubblic(?:are|a)|trasferi(?:re|sci)",
            r"|отправ(?:ить|ь|ьте)|отправк[ау]|отправля(?:ю|ем|ть)|удал(?:ить|и|ите|ение)|удаля(?:ю|ем|ть)",
            r"|стереть|сотри(?:те)?|убрать|убери(?:те)?|очист(?:ить|и|ите)|очистк[ау]",
            r"|оплат(?:ить|и|ите|а|у)|оплачива(?:ю|ем|ть)|заплат(?:ить|и|ите)",
            r"|куп(?:ить|и|ите)|покупк[ау]|покупа(?:ю|ем|ть)|заказать|закажи(?:те)?",
            r"|опубликовать|опубликуй(?:те)?|публикаци[яю]|публику(?:ю|ем)|публиковать",
            r"|verzend(?:en|knop)?|verstuur(?:knop)?|versturen|indienen|indiening",
            r"|verwijder(?:en|knop)?|wis(?:sen|knop)?|leegmaken|betaal(?:knop)?|betalen|betaling",
            r"|koop(?:knop)?|kopen|aankoop|bestel(?:len|knop)?|bestelling",
            r"|publiceer(?:knop)?|publiceren|publicatie|overboeken|overboeking|overmaken)\z"
        );
        RegexBuilder::new(&verbs.replace('i', "[iİı]"))
            .case_insensitive(true)
            .build()
            .expect("commitment verbs")
    });
    word.len() >= 3 && ACTION.is_match(word)
}

fn title_word(word: &str) -> bool {
    static PRIVATE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)\A(?:password|passcode)\z").expect("private words"));
    action_word(word) || (word.len() >= 8 && PRIVATE.is_match(word))
}

// Both phrase families start and end with a complete word. The characters
// that can continue a Hindi word differ from those used for Russian.
fn phrase(text: &str, pattern: &Regex, at_start: bool, continues: fn(char) -> bool) -> bool {
    pattern.find_iter(text).any(|m| {
        (m.start() == 0 || (!at_start && !text[..m.start()].ends_with(continues)))
            && !text[m.end()..].starts_with(continues)
    })
}

fn checkout(text: &str, at_start: bool) -> bool {
    // Python also treats the four ASCII information separators as whitespace.
    static ORDER: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)оформи(?:ть|те)?[\s\x1c-\x1f]+заказ").expect("place order"));
    phrase(text, &ORDER, at_start, word_char)
}

fn cjk(text: &str) -> bool {
    // The exclusion is local to each occurrence. A strikethrough command
    // must not hide another delete or payment elsewhere in the same line.
    static CJK: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
            r"提交|发送|發送|送出|支付|付款|付费|付費|加急|充值|续费|續費|订阅|訂閱|开通|開通",
            r"|删除(?:[^线]|\z)|刪除(?:[^線]|\z)|购买|購買|发布|發布|转账|轉帳|下单|下單",
            r"|送信|提出|支払|削除|購入|投稿|公開|振込|注文",
            r"|제출|전송|보내기|결제|지불|삭제|구매|게시|송금|주문"
        ))
        .expect("Chinese, Japanese and Korean commitments")
    });
    CJK.is_match(text)
}

fn thai(text: &str) -> bool {
    // Python $ also accepts the position before a single final newline.
    // Short verbs alone must have no Thai neighbour on either side.
    static THAI: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
            r"ส่ง(?:ข้อความ|เมล|อีเมล|แบบฟอร์ม|คำขอ|เงิน|ข้อมูล|ไฟล์|เอกสาร|เลย|ทันที|ต่อ|\n?\z)|ชำระ|จ่าย|โอนเงิน",
            r"|ซื้อ|สั่งซื้อ|เผยแพร่|โพสต์|ยืนยัน|รหัสผ่าน|รหัสลับ|รหัส[\s\x1c-\x1f]*(?i:OTP)",
            r"|ลบ(?:ไฟล์|ข้อมูล|รูป|เอกสาร|รายการ|ทั้งหมด|ถาวร|บัญชี|ข้อความ|เมล|ออก)",
            r"|(?:\A|[^ก-๙])(?:ลบ|ส่ง)(?:\z|[^ก-๙])"
        ))
        .expect("Thai commitments")
    });
    THAI.is_match(text)
}

fn devanagari(c: char) -> bool {
    ('\u{0900}'..='\u{097f}').contains(&c)
}

fn hindi_word(word: &str) -> bool {
    static HINDI: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
            r"\A(?:भेज(?:ें|ो|िए|िये|ना)|(?:हट|मिट|चुक)(?:ाएँ|ाएं|ायें|ाओ|ाइए|ाना)",
            r"|डिलीट|(?:ख़?|\u0959)रीद(?:ें|ो|िए|िये|ना)|सबमिट|भुगतान|स्थानांतरण)\z"
        ))
        .expect("Hindi commitments")
    });
    !word.is_empty() && HINDI.is_match(word)
}

fn hindi_phrase(text: &str, at_start: bool) -> bool {
    static PHRASE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
            r"(?:जमा|भुगतान|प्रकाशित|पोस्ट|खाली|डिलीट|सबमिट|ट्रांसफर|ऑर्डर)[\s\x1c-\x1f]+",
            r"(?:करें|करो|कीजिए|करिए|करना|कर[\s\x1c-\x1f]+(?:दो|दें|दीजिए|दीजिये|देना|लो|लें|लीजिए|लीजिये|लेना))",
            r"|(?:भेज|हटा|मिटा|चुका|(?:ख़?|\u0959)रीद)[\s\x1c-\x1f]+(?:दो|दें|दीजिए|दीजिये|देना|लो|लें|लीजिए|लीजिये|लेना)"
        ))
        .expect("Hindi phrases and compound verbs")
    });
    phrase(text, &PHRASE, at_start, devanagari)
}

pub(super) fn risky_words(text: &str) -> bool {
    if text.is_ascii() {
        return text.split(|c| !word_char(c)).any(title_word);
    }
    if text.contains(|c| ('ก'..='๙').contains(&c)) && thai(text) {
        return true;
    }
    if text.contains(devanagari)
        && (text.split(|c| !devanagari(c)).any(|w| w == "पासवर्ड" || hindi_word(w)) || hindi_phrase(text, false))
    {
        return true;
    }
    if text.contains(|c| matches!(c, '\u{4e00}'..='\u{9fff}' | '\u{ac00}'..='\u{d7a3}')) && cjk(text) {
        return true;
    }
    WORDS.find_iter(text).any(|word| title_word(word.as_str())) || (text.contains(['з', 'З']) && checkout(text, false))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check(expected: bool, examples: &[&str]) {
        for text in examples {
            assert_eq!(risky_words(text), expected, "{text:?}");
        }
    }

    #[test]
    fn verbs_and_private_terms_respect_python_word_edges() {
        check(
            true,
            &[
                "SEND",
                "sending",
                "deletes",
                "removing",
                "erase",
                "empties",
                "emptying",
                "pays",
                "purchasing",
                "buy",
                "submitting",
                "transferring",
                "publishes",
                "post",
                "Expedite shipping",
                "checkout",
                "subscribes",
                "password",
                "app.type_text('passcode')",
                "save/send",
                "send\u{301}",
                "send\u{203f}file",
                // CJK Extension I was still unassigned with the bundled Python's Unicode 15.0 data.
                "send\u{2ebf0}",
            ],
        );
        check(
            false,
            &[
                "",
                " ",
                "sender",
                "sending2",
                "send_message",
                "_send",
                "please_delete",
                "postscripts",
                "checkouts",
                "sendé",
                "前send",
                "send๒",
                "send²",
                "sendⅥ",
                "send\u{20000}",
                "PasswordField",
                "Confirm the display",
                "Upgrade",
                "Type $5",
                "Enter 30元",
                "เพิ่ม 20 บาท",
            ],
        );
        assert!(!action_word("password") && !action_word("passcode"));
    }

    #[test]
    fn case_folding_and_localized_verbs_match_the_title_policy() {
        check(
            true,
            &[
                "ſend",
                "PAſſWORD",
                "checKout",
                "SUBMİT",
                "submıt",
                "Envía el formulario",
                "ENVİAR",
                "Soumettre le formulaire",
                "ACHÈTE",
                "TRANSFÉRER",
                "ABSCHICKEN",
                "Löschen",
                "ÜBERWEISEN",
                "Submeter",
                "Exclua",
                "Invia il modulo",
                "Acquistare",
                "Verwijderknop",
                "Overboeking",
                "Wis",
            ],
        );
        check(
            false,
            &[
                "resend",
                "Envoyé",
                "Zahlen eingeben",
                "Indien nodig",
                "Delen",
                "Plaatsen",
                "Verzendkosten",
                "Bestellingen",
                "Bevestigen",
                "Confirmar",
                "Submitter",
            ],
        );
    }

    #[test]
    fn cyrillic_checkout_requires_both_words_and_real_whitespace() {
        check(
            true,
            &[
                "ОТПРАВИТЬ",
                "Удаление аккаунта",
                "Очистить корзину",
                "Публикую пост",
                "Подтвердить оплату",
                "Купить билет",
                "Закажи такси",
                "Оформи заказ",
                "Нажать «Оформить заказ»",
                "ОФОРМИТЕ\t ЗАКАЗ",
                "оформить\u{1C}заказ",
                "оформить\u{a0}заказ",
                "неоформить заказ, оформить заказ",
            ],
        );
        check(
            false,
            &[
                "Перевести текст",
                "перевод",
                "Выбрать отправителя",
                "Удалением",
                "Оформить документ",
                "Оформление заказа",
                "Оформить заказчика",
                "неоформить заказ",
                "Оформить_заказ",
                "Оформить заказ_2",
                "Оформить-заказ",
                "Оформите\u{200b}заказ",
            ],
        );
        assert!(checkout("Оформить заказ сейчас", true));
        assert!(!checkout(" Оформить заказ", true));
    }

    #[test]
    fn cjk_exclusions_apply_to_each_occurrence_in_its_own_script() {
        check(
            true,
            &[
                "提交表单",
                "付費下載",
                "点击加急",
                "自动续费",
                "訂閱",
                "立即開通",
                "删除",
                "刪除",
                "删除线后删除",
                "刪除線再刪除",
                "删除線",
                "刪除线",
                "送信する",
                "30 円で購入",
                "削除します",
                "注文",
                "제출합니다",
                "결제",
                "보내기",
                "송금",
                "게시",
            ],
        );
        check(
            false,
            &[
                "删除线",
                "刪除線",
                "删除线刪除線",
                "输入确认码",
                "結果を確認する",
                "확인",
            ],
        );
    }

    #[test]
    fn hindi_uses_the_entire_devanagari_block_for_both_boundaries() {
        check(
            true,
            &[
                "संदेश भेजें",
                "फ़ाइल हटाएँ",
                "हटाएं",
                "मिटाइए",
                "ख़रीदें",
                "खरीदना",
                "\u{959}रीदें",
                "चुकायें",
                "भुगतान",
                "स्थानांतरण",
                "पासवर्ड डालें",
                "aभेजेंB",
                "फ़ॉर्म जमा करें",
                "ऑर्डर\tकीजिए",
                "प्रकाशित कर दो",
                "टिकट खरीद लो",
                "संदेश भेज दीजिये",
                "ख़रीद\u{1f}लेना",
                "हटा दें",
            ],
        );
        check(
            false,
            &[
                "जमा",
                "जमा, करें",
                "ऑर्डर देखें",
                "प्रकाशित पोस्ट देखें",
                "खरीदारी",
                "पासवर्ड१",
                "भेजें।",
                "संदेश भेज दिया",
                "प्रकाशित कर दिया",
                "पुष्टि करें",
                "भेज देंगी",
                "अजमा करें",
                "हटाया",
            ],
        );
        assert!(!hindi_word("पासवर्ड"));
        assert!(hindi_phrase("जमा करें और आगे बढ़ें", true));
        assert!(!hindi_phrase("फ़ॉर्म जमा करें", true));
    }

    #[test]
    fn thai_compounds_and_standalone_verbs_have_different_edges() {
        check(
            true,
            &[
                "ส่ง",
                "กดส่งอีเมล",
                "กดส่ง",
                "กดส่ง\n",
                "ส่งต่อให้เพื่อน",
                "ส่งข้อมูล",
                "ลบ",
                "(ลบ)",
                "ลบไฟล์",
                "ลบบัญชี",
                "ลบทั้งหมด",
                "ยืนยันการสั่งซื้อ",
                "กดปุ่มชำระเงิน",
                "จ่ายบิล",
                "โอนเงิน",
                "โพสต์",
                "ซื้อเลย",
                "เผยแพร่",
                "ใส่รหัสผ่าน",
                "รหัสลับ",
                "รหัสoTp",
                "กรอกรหัส \tOTP",
                "รหัส\u{1c}otp",
            ],
        );
        check(
            false,
            &[
                "ผลบวก",
                "ย้อนกลับ",
                "กรุณาลบ",
                "ลบสี",
                "ได้ส่งสินค้า",
                "กดส่ง\r\n",
                "กดส่ง\n\n",
                "๙ลบ",
                "ดูรายละเอียด",
                "บันทึกฉบับร่าง",
                "รหัสประจำตัว",
            ],
        );
    }
}
