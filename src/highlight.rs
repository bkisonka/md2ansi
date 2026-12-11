//! Подсветка синтаксиса кодовых блоков: ключевые слова, строки,
//! комментарии, числа. Ноль крейтов — ручной сканер по символам с состоянием
//! блочных комментариев между строками. Для неизвестных языков — «универсальный»
//! режим (// и # комментарии, кавычки, числа); блок без языка не подсвечивается:
//! угадывать язык по тексту — плодить ложные срабатывания. Формула (язык math)
//! — не код и не подсвечивается: разбор LaTeX на «строки» и «числа» ломал бы
//! её как раз там, где важна дословность.

use crate::ansi::Style;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lang {
    Rust,
    Js,
    Python,
    Shell,
    Go,
    C,
    Json,
    Generic,
}

/// Язык блока по info-строке забора: None — язык не указан или подсветка
/// не нужна (формула).
pub fn lang_of(info: Option<&str>) -> Option<Lang> {
    let info = info?;
    let first = info.split([' ', '\t']).next().unwrap_or("").to_lowercase();
    Some(match first.as_str() {
        "rust" | "rs" => Lang::Rust,
        "js" | "javascript" | "ts" | "typescript" | "jsx" | "tsx" => Lang::Js,
        "python" | "py" | "python3" => Lang::Python,
        "sh" | "bash" | "zsh" | "shell" => Lang::Shell,
        "go" | "golang" => Lang::Go,
        "c" | "cpp" | "c++" | "h" | "hpp" => Lang::C,
        "json" => Lang::Json,
        "math" => return None,
        _ => Lang::Generic,
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tok {
    Plain,
    Keyword,
    Str,
    Comment,
    Number,
}

pub fn style_of(tok: Tok) -> Style {
    match tok {
        Tok::Plain => Style::code_block(),
        Tok::Keyword => Style::code_kw(),
        Tok::Str => Style::code_str(),
        Tok::Comment => Style::code_comment(),
        Tok::Number => Style::code_num(),
    }
}

const RUST_KW: &[&str] = &[
    "as", "async", "await", "break", "const", "continue", "crate", "dyn", "else", "enum", "extern",
    "false", "fn", "for", "if", "impl", "in", "let", "loop", "match", "mod", "move", "mut", "pub",
    "ref", "return", "self", "Self", "static", "struct", "super", "trait", "true", "type",
    "unsafe", "use", "where", "while",
];
const JS_KW: &[&str] = &[
    "async",
    "await",
    "break",
    "case",
    "catch",
    "class",
    "const",
    "continue",
    "default",
    "delete",
    "do",
    "else",
    "export",
    "extends",
    "false",
    "finally",
    "for",
    "function",
    "if",
    "import",
    "in",
    "instanceof",
    "let",
    "new",
    "null",
    "of",
    "return",
    "static",
    "super",
    "switch",
    "this",
    "throw",
    "true",
    "try",
    "typeof",
    "undefined",
    "var",
    "void",
    "while",
    "yield",
];
const PY_KW: &[&str] = &[
    "and", "as", "assert", "async", "await", "break", "class", "continue", "def", "del", "elif",
    "else", "except", "False", "finally", "for", "from", "global", "if", "import", "in", "is",
    "lambda", "None", "nonlocal", "not", "or", "pass", "raise", "return", "True", "try", "while",
    "with", "yield",
];
const SH_KW: &[&str] = &[
    "case", "do", "done", "elif", "else", "esac", "fi", "for", "function", "if", "in", "return",
    "then", "until", "while",
];
const GO_KW: &[&str] = &[
    "break",
    "case",
    "chan",
    "const",
    "continue",
    "default",
    "defer",
    "else",
    "fallthrough",
    "for",
    "func",
    "go",
    "goto",
    "if",
    "import",
    "interface",
    "map",
    "package",
    "range",
    "return",
    "select",
    "struct",
    "switch",
    "type",
    "var",
];
const C_KW: &[&str] = &[
    "auto",
    "break",
    "case",
    "char",
    "const",
    "continue",
    "default",
    "do",
    "double",
    "else",
    "enum",
    "extern",
    "false",
    "float",
    "for",
    "goto",
    "if",
    "inline",
    "int",
    "long",
    "nullptr",
    "register",
    "return",
    "short",
    "signed",
    "sizeof",
    "static",
    "struct",
    "switch",
    "template",
    "this",
    "true",
    "typedef",
    "typename",
    "union",
    "unsigned",
    "void",
    "while",
    "class",
    "namespace",
    "public",
    "private",
    "protected",
    "virtual",
];
const JSON_KW: &[&str] = &["true", "false", "null"];

fn keywords(lang: Lang) -> &'static [&'static str] {
    match lang {
        Lang::Rust => RUST_KW,
        Lang::Js => JS_KW,
        Lang::Python => PY_KW,
        Lang::Shell => SH_KW,
        Lang::Go => GO_KW,
        Lang::C => C_KW,
        Lang::Json => JSON_KW,
        Lang::Generic => &[],
    }
}

fn line_comment_prefix(lang: Lang) -> Option<&'static str> {
    match lang {
        Lang::Rust | Lang::Js | Lang::Go | Lang::C => Some("//"),
        Lang::Python | Lang::Shell => Some("#"),
        Lang::Json | Lang::Generic => None,
    }
}

fn block_comment(lang: Lang) -> bool {
    matches!(lang, Lang::Rust | Lang::Js | Lang::Go | Lang::C)
}

/// Сегменты строки: (текст, токен). Состояние блочного комментария тянется
/// между строками вызова.
pub struct Highlighter {
    lang: Lang,
    in_block_comment: bool,
}

impl Highlighter {
    pub fn new(lang: Lang) -> Self {
        Self {
            lang,
            in_block_comment: false,
        }
    }

    pub fn highlight_line(&mut self, line: &str) -> Vec<(String, Tok)> {
        let mut out: Vec<(String, Tok)> = Vec::new();
        let push = |text: &str, tok: Tok, out: &mut Vec<(String, Tok)>| {
            if text.is_empty() {
                return;
            }
            if let Some(last) = out.last_mut() {
                if last.1 == tok {
                    last.0.push_str(text);
                    return;
                }
            }
            out.push((text.to_string(), tok));
        };
        let kw = keywords(self.lang);
        let lc = line_comment_prefix(self.lang);
        let bcomment = block_comment(self.lang);
        let chars: Vec<char> = line.chars().collect();
        // байтовое начало каждого символа: хвост берётся срезом, а не копией —
        // сборка `String` на каждом шаге делала разбор строки квадратичным
        let bytes: Vec<usize> = line.char_indices().map(|(b, _)| b).collect();
        let at = |i: usize| bytes.get(i).copied().unwrap_or(line.len());
        let mut i = 0usize;
        let mut plain = String::new();
        while i < chars.len() {
            let rest = &line[at(i)..];
            // внутри блочного комментария ищем конец
            if self.in_block_comment {
                if let Some(byte_pos) = rest.find("*/") {
                    // find() даёт БАЙТЫ — переводим в символы (i ходит по символам)
                    let char_pos = rest[..byte_pos].chars().count();
                    push(
                        &chars[i..i + char_pos + 2].iter().collect::<String>(),
                        Tok::Comment,
                        &mut out,
                    );
                    self.in_block_comment = false;
                    i += char_pos + 2;
                    continue;
                }
                push(rest, Tok::Comment, &mut out);
                return out; // вся строка — комментарий
            }
            // строчный комментарий — до конца строки
            if let Some(prefix) = lc {
                if rest.starts_with(prefix) {
                    push(&plain, Tok::Plain, &mut out);
                    plain.clear();
                    push(rest, Tok::Comment, &mut out);
                    return out;
                }
            }
            // начало блочного комментария
            if bcomment && rest.starts_with("/*") {
                push(&plain, Tok::Plain, &mut out);
                plain.clear();
                self.in_block_comment = true;
                continue; // блок обработается на следующей итерации
            }
            // строки: "…" и '…' с \-экранированием (в shell и «'» и «"» равноправны).
            // В универсальном режиме апостроф внутри слова (don't, d'article) —
            // не открывающая кавычка: язык неизвестен, и текст может оказаться прозой
            if chars[i] == '\'' && self.lang == Lang::Generic && i > 0 && is_word(&chars[i - 1]) {
                plain.push(chars[i]);
                i += 1;
                continue;
            }
            if matches!(chars[i], '"' | '\'') && self.lang != Lang::Json || chars[i] == '"' {
                let quote = chars[i];
                push(&plain, Tok::Plain, &mut out);
                plain.clear();
                let start = i;
                i += 1;
                while i < chars.len() {
                    if chars[i] == '\\' && i + 1 < chars.len() {
                        i += 2;
                        continue;
                    }
                    if chars[i] == quote {
                        i += 1;
                        break;
                    }
                    i += 1;
                }
                let s: String = chars[start..i.min(chars.len())].iter().collect();
                push(&s, Tok::Str, &mut out);
                continue;
            }
            // числа: десятичные и 0x-hex с _
            if chars[i].is_ascii_digit() && (i == 0 || !is_word(&chars[i - 1])) {
                push(&plain, Tok::Plain, &mut out);
                plain.clear();
                let start = i;
                if chars[i] == '0' && i + 1 < chars.len() && matches!(chars[i + 1], 'x' | 'X') {
                    i += 2;
                    while i < chars.len() && (chars[i].is_ascii_hexdigit() || chars[i] == '_') {
                        i += 1;
                    }
                } else {
                    while i < chars.len() && (chars[i].is_ascii_digit() || chars[i] == '_') {
                        i += 1;
                    }
                }
                let s: String = chars[start..i].iter().collect();
                push(&s, Tok::Number, &mut out);
                continue;
            }
            // слова: ключевые слова
            if chars[i].is_alphabetic() || chars[i] == '_' {
                let start = i;
                while i < chars.len() && (chars[i].is_alphanumeric() || chars[i] == '_') {
                    i += 1;
                }
                let word: String = chars[start..i].iter().collect();
                if kw.contains(&word.as_str()) {
                    push(&plain, Tok::Plain, &mut out);
                    plain.clear();
                    push(&word, Tok::Keyword, &mut out);
                    continue;
                }
                plain.push_str(&word);
                continue;
            }
            let c = chars[i];
            plain.push(c);
            i += 1;
        }
        push(&plain, Tok::Plain, &mut out);
        out
    }
}

fn is_word(c: &char) -> bool {
    c.is_alphanumeric() || *c == '_'
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kinds(line: &str, lang: Lang, in_block: &mut bool) -> Vec<(String, Tok)> {
        let mut h = Highlighter {
            lang,
            in_block_comment: *in_block,
        };
        let out = h.highlight_line(line);
        *in_block = h.in_block_comment;
        out
    }

    #[test]
    fn rust_basics() {
        let mut b = false;
        let out = kinds("let x = 42; // число", Lang::Rust, &mut b);
        assert_eq!(out[0], ("let".into(), Tok::Keyword));
        assert!(out.iter().any(|(s, t)| s == "42" && *t == Tok::Number));
        assert!(out
            .iter()
            .any(|(s, t)| s == "// число" && *t == Tok::Comment));
    }

    #[test]
    fn strings_with_escapes() {
        let mut b = false;
        let out = kinds(r#"let s = "a\"b";"#, Lang::Rust, &mut b);
        assert!(out.iter().any(|(s, t)| s == r#""a\"b""# && *t == Tok::Str));
        let out = kinds("print('hello')", Lang::Python, &mut b);
        assert!(out.iter().any(|(s, t)| s == "'hello'" && *t == Tok::Str));
    }

    #[test]
    fn block_comment_spans_lines() {
        let mut b = false;
        let out = kinds("/* начало", Lang::C, &mut b);
        assert_eq!(out[0].1, Tok::Comment);
        assert!(b, "флаг блочного комментария выставлен");
        let out = kinds("конец */ x = 5", Lang::C, &mut b);
        assert_eq!(out[0].1, Tok::Comment);
        let plain_text: String = out
            .iter()
            .filter(|(_, t)| *t == Tok::Plain)
            .map(|(s, _)| s.as_str())
            .collect();
        assert!(
            plain_text.contains("x = "),
            "хвост после блока — plain: {plain_text:?}"
        );
        assert!(out.iter().any(|(s, t)| s == "5" && *t == Tok::Number));
        assert!(!b, "блок закрыт");
    }

    #[test]
    fn shell_hash_comment() {
        let mut b = false;
        let out = kinds("echo hi # комментарий", Lang::Shell, &mut b);
        assert!(out
            .iter()
            .any(|(s, t)| s == "# комментарий" && *t == Tok::Comment));
        // в js # не комментарий
        let out = kinds("x = a # b", Lang::Js, &mut b);
        assert!(out
            .iter()
            .any(|(s, t)| s.contains('#') && *t != Tok::Comment));
    }

    #[test]
    fn json_literals() {
        let mut b = false;
        let out = kinds(r#"{"ok": true, "n": null}"#, Lang::Json, &mut b);
        assert!(out.iter().any(|(s, t)| s == "true" && *t == Tok::Keyword));
        assert!(out.iter().any(|(s, t)| s == "null" && *t == Tok::Keyword));
    }

    #[test]
    fn number_not_part_of_ident() {
        let mut b = false;
        let out = kinds("x1 = 2", Lang::Rust, &mut b);
        // x1 — слово (не число), 2 — число; соседние Plain сливаются в один сегмент
        let plain_text: String = out
            .iter()
            .filter(|(_, t)| *t == Tok::Plain)
            .map(|(s, _)| s.as_str())
            .collect();
        assert!(plain_text.contains("x1"), "{plain_text:?}");
        assert!(out.iter().any(|(s, t)| s == "2" && *t == Tok::Number));
    }

    /// Хвост строки берётся срезом, а не копией: со сборкой `String` на каждом
    /// шаге строка из пунктуации разбиралась квадратично (80 000 знаков — 2 с).
    #[test]
    fn long_punctuation_line_is_linear() {
        let line = "!".repeat(80_000);
        let mut h = Highlighter::new(Lang::Rust);
        let t = std::time::Instant::now();
        let out = h.highlight_line(&line);
        assert_eq!(out.iter().map(|(s, _)| s.len()).sum::<usize>(), 80_000);
        assert!(t.elapsed().as_secs() < 1, "{:?}", t.elapsed());
    }

    #[test]
    fn lang_detection() {
        assert_eq!(lang_of(Some("rust")), Some(Lang::Rust));
        assert_eq!(lang_of(Some("ts")), Some(Lang::Js));
        assert_eq!(lang_of(Some("python3")), Some(Lang::Python));
        assert_eq!(lang_of(Some("bash")), Some(Lang::Shell));
        assert_eq!(lang_of(Some("c++")), Some(Lang::C));
        assert_eq!(lang_of(Some("мысль")), Some(Lang::Generic));
        assert_eq!(lang_of(None), None, "без языка блок не подсвечивается");
    }

    #[test]
    fn generic_apostrophe_is_not_a_quote() {
        let mut b = false;
        let out = kinds("it isn't \"quoted\" text", Lang::Generic, &mut b);
        assert!(
            out.iter().any(|(s, t)| s == "\"quoted\"" && *t == Tok::Str),
            "{out:?}"
        );
        assert!(
            out.iter()
                .all(|(s, t)| *t != Tok::Str || s.starts_with('"')),
            "апостроф не открывает строку: {out:?}"
        );
        // в известном языке апостроф — обычная кавычка языка
        let out = kinds("s = 'x'", Lang::Python, &mut b);
        assert!(out.iter().any(|(s, t)| s == "'x'" && *t == Tok::Str));
    }
}
