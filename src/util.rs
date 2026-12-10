//! Утилиты порта: экранирование, пробельные классы ECMAScript, нормализация
//! меток, percent-encoding адресов, безопасные схемы. Каждый помощник
//! воспроизводит поведение соответствующей функции md-editor.js, включая
//! юникодные детали JS (набор \s, trim, UTF-16-единицы при фланкинге).

use std::borrow::Cow;

use crate::entities::{decode_entities, decode_entity};

/// Концы строк — как у парсера: CRLF и одинокий CR — это перевод строки
/// (спека CommonMark). Линтер делит текст на строки тем же правилом, иначе
/// его нумерация уедет от маски заборов. Без CR текст не копируется.
pub fn normalize_eol(text: &str) -> Cow<'_, str> {
    if !text.contains('\r') {
        Cow::Borrowed(text)
    } else {
        Cow::Owned(text.replace("\r\n", "\n").replace('\r', "\n"))
    }
}

/// esc (md-editor.js:42): экранирует ровно четыре символа.
pub fn esc(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            _ => out.push(c),
        }
    }
    out
}

/// ECMAScript \s: NBSP и прочие юникодные пробелы — тоже пробелы
/// (в отличие от isAsciiWs ниже; NBSP в тексте — обычный символ по спеке).
#[inline]
pub fn is_js_ws(c: char) -> bool {
    matches!(
        c,
        '\u{09}'
            | '\u{0A}'
            | '\u{0B}'
            | '\u{0C}'
            | '\u{0D}'
            | '\u{20}'
            | '\u{A0}'
            | '\u{1680}'
            | '\u{2000}'
            ..='\u{200A}'
                | '\u{2028}'
                | '\u{2029}'
                | '\u{202F}'
                | '\u{205F}'
                | '\u{3000}'
                | '\u{FEFF}'
    )
}

/// ASCII-пробельные по спеке (md-editor.js:91).
#[inline]
pub fn is_ascii_ws(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\n' | '\r' | '\u{0B}' | '\u{0C}')
}

/// Пустая строка по спеке — только пробелы и табуляция (md-editor.js:93).
pub fn is_blank_line(l: &str) -> bool {
    l.bytes().all(|b| b == b' ' || b == b'\t')
}

/// ECMAScript String.prototype.trim: набор \s с обоих концов.
pub fn js_trim(s: &str) -> &str {
    s.trim_matches(is_js_ws)
}

/// Нормализация метки ссылки (md-editor.js:63): ß/ẞ → ss, свёртка \s+,
/// trim, нижний регистр.
pub fn normalize_label(l: &str) -> String {
    let mut s = String::with_capacity(l.len());
    let mut prev_ws = false;
    for c in l.chars() {
        if is_js_ws(c) {
            if !prev_ws {
                s.push(' ');
            }
            prev_ws = true;
        } else {
            prev_ws = false;
            if c == '\u{DF}' || c == '\u{1E9E}' {
                s.push_str("ss");
            } else {
                s.push(c);
            }
        }
    }
    js_trim(&s).to_lowercase()
}

/// Метка ссылки не может содержать неэкранированных скобок (спека #547/#548).
pub fn contains_unescaped_bracket(l: &str) -> bool {
    let mut chars = l.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            // экранирован следующий символ целиком
            chars.next();
            continue;
        }
        if c == '[' || c == ']' {
            return true;
        }
    }
    false
}

/// Снятие экранирований и entities — unescapeString эталона (для адресов и
/// заголовков ссылок). Позиция i всегда на границе символа.
pub fn unescape_string(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.char_indices().peekable();
    while let Some((i, c)) = chars.next() {
        if c == '\\' {
            if let Some(&(_, nc)) = chars.peek() {
                if crate::unipunct::is_ascii_punct(nc) {
                    out.push(nc);
                    chars.next();
                    continue;
                }
            }
            out.push(c);
        } else if c == '&' {
            match decode_entity(&s[i..]) {
                Some((repl, len)) => {
                    out.push_str(&repl);
                    // перепрыгиваем съеденные байты (там только ASCII)
                    while let Some(&(j, _)) = chars.peek() {
                        if j < i + len {
                            chars.next();
                        } else {
                            break;
                        }
                    }
                }
                None => out.push(c),
            }
        } else {
            out.push(c);
        }
    }
    out
}

const URI_KEEP: &[u8] = b";/?:@&=+$,-_.!~*'()#";

#[inline]
fn is_hex_byte(b: u8) -> bool {
    b.is_ascii_digit() || (b'a'..=b'f').contains(&b) || (b'A'..=b'F').contains(&b)
}

/// percent-encoding адресов — правила mdurl из эталона (md-editor.js:185–202).
/// Байтовый обход эквивалентен посимвольному JS: encodeURIComponent покрывает
/// каждый байт многобайтовых символов процент-парами, а одиночные суррогаты
/// (ветка %EF%BF%BD в JS) в Rust-строках невозможны — вход всегда валидный UTF-8.
pub fn encode_uri(u: &str) -> String {
    let b = u.as_bytes();
    let mut out = String::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        let c = b[i];
        // валидная %XX-последовательность проходит как есть (условие как в JS)
        if c == b'%' && i + 2 < b.len() && is_hex_byte(b[i + 1]) && is_hex_byte(b[i + 2]) {
            out.push_str(&u[i..i + 3]);
            i += 3;
            continue;
        }
        if c < 128 {
            if c.is_ascii_alphanumeric() || URI_KEEP.contains(&c) {
                out.push(c as char);
            } else {
                out.push('%');
                out.push_str(&format!("{:02X}", c));
            }
            i += 1;
            continue;
        }
        // каждый байт многобайтового символа — процент-парой (как encodeURIComponent)
        out.push('%');
        out.push_str(&format!("{:02X}", c));
        i += 1;
    }
    out
}

/// Схемы, запрещённые в адресах ссылок; остальные схемы по спеке валидны
/// (<irc://…> и даже <made-up-scheme://…> — ссылки). Обфускации вида
/// "java\tscript:" / "java&#115;cript:" мешает нормализация ниже.
const BAD_SCHEMES: &[&str] = &[
    "javascript",
    "vbscript",
    "data",
    "blob",
    "file",
    "about",
    "view-source",
    "jar",
    "livescript",
    "mocha",
    "chrome",
    "resource",
];

/// safeHref (md-editor.js:54–61): entities расшифровываются до проверки,
/// управляющие символы и пробелы вырезаются, относительные адреса валидны.
pub fn safe_href(u: &str) -> bool {
    let decoded = decode_entities(u);
    let mut stripped = String::with_capacity(decoded.len());
    for c in decoded.chars() {
        let drop = is_js_ws(c) || matches!(c, '\u{00}'..='\u{1F}') || c == '\u{7F}';
        if !drop {
            stripped.push(c);
        }
    }
    // ^([a-zA-Z][a-zA-Z0-9+.-]{1,31}): — схема длиной 2..=32
    let b = stripped.as_bytes();
    if matches!(b.first(), Some(c) if c.is_ascii_alphabetic()) {
        let mut n = 1;
        while n < 32
            && matches!(b.get(n), Some(c) if c.is_ascii_alphanumeric() || matches!(c, b'+' | b'.' | b'-'))
        {
            n += 1;
        }
        if n >= 2 && b.get(n) == Some(&b':') {
            let scheme = stripped[..n].to_lowercase();
            return !BAD_SCHEMES.contains(&scheme.as_str());
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn esc_escapes_four_chars() {
        assert_eq!(esc("a<b>&\"c"), "a&lt;b&gt;&amp;&quot;c");
        assert_eq!(esc("it's"), "it's", "одинарная кавычка не экранируется");
    }

    #[test]
    fn ws_classes() {
        assert!(is_js_ws('\u{A0}'));
        assert!(is_js_ws('\u{FEFF}'));
        assert!(!is_js_ws('x'));
        assert!(is_ascii_ws(' '));
        assert!(!is_ascii_ws('\u{A0}'), "NBSP — обычный символ по спеке");
        assert!(is_blank_line("  \t "));
        assert!(!is_blank_line(" x"));
        assert_eq!(js_trim("\u{A0}x\u{3000}"), "x");
        assert_eq!(js_trim(" x\t"), "x");
    }

    #[test]
    fn labels() {
        assert_eq!(normalize_label("  Í\u{A0}ß "), "í ss");
        assert_eq!(normalize_label("ẞ"), "ss");
        assert_eq!(normalize_label("FOO\tbar  baz"), "foo bar baz");
        assert_eq!(normalize_label(""), "");
        assert!(contains_unescaped_bracket("a[b"));
        assert!(!contains_unescaped_bracket("a\\[b"));
        assert!(!contains_unescaped_bracket("ab"));
        assert!(
            contains_unescaped_bracket("a\\\\]"),
            "второй ] неэкранирован"
        );
    }

    #[test]
    fn uri_encoding() {
        assert_eq!(encode_uri("a b/c"), "a%20b/c");
        assert_eq!(encode_uri("%41"), "%41", "валидная пара проходит");
        assert_eq!(encode_uri("%4z"), "%254z");
        assert_eq!(encode_uri("%"), "%25");
        assert_eq!(encode_uri("→"), "%E2%86%92");
        assert_eq!(encode_uri("😀"), "%F0%9F%98%80");
        assert_eq!(encode_uri("a&b=c#d"), "a&b=c#d", "keep-набор не кодируется");
        assert_eq!(encode_uri("héllo"), "h%C3%A9llo");
    }

    #[test]
    fn href_safety() {
        assert!(!safe_href("javascript:x"));
        assert!(!safe_href("java\tscript:x"));
        assert!(!safe_href("java&#115;cript:x"));
        assert!(!safe_href("DATA:text/html,x"));
        assert!(safe_href("irc://host/x"));
        assert!(safe_href("HTTPS://example.com"));
        assert!(safe_href("page.md"));
        assert!(safe_href("#frag"));
        assert!(safe_href(""));
        assert!(
            safe_href("a:"),
            "односимвольная схема — относительный адрес"
        );
    }

    #[test]
    fn unescape() {
        assert_eq!(unescape_string("a\\*b"), "a*b");
        assert_eq!(
            unescape_string("a\\zb"),
            "a\\zb",
            "не пунктуация — слэш остаётся"
        );
        assert_eq!(unescape_string("&amp;x"), "&x");
        assert_eq!(unescape_string("&nope;"), "&nope;");
        assert_eq!(
            unescape_string("\\&amp;"),
            "&amp;",
            "слэш экранирует «&» буквально, хвост — как есть"
        );
        assert_eq!(unescape_string("\\&"), "&");
    }

    #[test]
    fn normalize_eol_lines() {
        assert_eq!(normalize_eol("a\r\nb\r\rc\rd"), "a\nb\n\nc\nd");
        // без CR текст не копируется
        assert!(matches!(normalize_eol("a\nb"), Cow::Borrowed("a\nb")));
    }
}
