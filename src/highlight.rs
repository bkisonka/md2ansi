//! Подсветка синтаксиса кодовых блоков: ключевые слова, строки,
//! комментарии, числа. Ноль крейтов — ручной сканер по символам с состоянием
//! блочных комментариев между строками (в Rust они вкладываются — глубина,
//! в остальных языках — флаг «открыт/закрыт»). Для неизвестных языков —
//! «универсальный» режим (// и # комментарии, кавычки, числа); блок без
//! языка не подсвечивается: угадывать язык по тексту — плодить ложные
//! срабатывания. Формула (язык math) — не код и не подсвечивается: разбор
//! LaTeX на «строки» и «числа» ломал бы её как раз там, где важна дословность.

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

fn line_comment_prefixes(lang: Lang) -> &'static [&'static str] {
    match lang {
        Lang::Rust | Lang::Js | Lang::Go | Lang::C => &["//"],
        Lang::Python | Lang::Shell => &["#"],
        // язык неизвестен — пробуем оба распространённых префикса
        Lang::Generic => &["//", "#"],
        Lang::Json => &[],
    }
}

fn block_comment(lang: Lang) -> bool {
    matches!(lang, Lang::Rust | Lang::Js | Lang::Go | Lang::C)
}

/// вкладываются ли блочные комментарии: в Rust — да, в остальных нет
fn nests_block_comments(lang: Lang) -> bool {
    lang == Lang::Rust
}

/// Сегменты строки: (текст, токен). Состояние блочного комментария тянется
/// между строками вызова.
pub struct Highlighter {
    lang: Lang,
    /// глубина блочного комментария: 0 — вне комментария
    block_depth: usize,
}

impl Highlighter {
    pub fn new(lang: Lang) -> Self {
        Self {
            lang,
            block_depth: 0,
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
        let lc = line_comment_prefixes(self.lang);
        let bcomment = block_comment(self.lang);
        let nesting = nests_block_comments(self.lang);
        let chars: Vec<char> = line.chars().collect();
        // байтовое начало каждого символа: хвост берётся срезом, а не копией —
        // сборка `String` на каждом шаге делала разбор строки квадратичным
        let bytes: Vec<usize> = line.char_indices().map(|(b, _)| b).collect();
        let at = |i: usize| bytes.get(i).copied().unwrap_or(line.len());
        let mut i = 0usize;
        let mut plain = String::new();
        while i < chars.len() {
            let rest = &line[at(i)..];
            // внутри блочного комментария: конец — первая `*/`; в Rust
            // вложенные `/*` углубляют, в остальных языках это просто текст
            if self.block_depth > 0 {
                // find() даёт БАЙТЫ — переводим в символы (i ходит по символам)
                let to_char = |byte: usize| rest[..byte].chars().count();
                let close = rest.find("*/").map(to_char);
                let open = if nesting {
                    rest.find("/*").map(to_char)
                } else {
                    None
                };
                match (open, close) {
                    (Some(o), c) if c.map_or(true, |c| o < c) => {
                        push(
                            &chars[i..i + o + 2].iter().collect::<String>(),
                            Tok::Comment,
                            &mut out,
                        );
                        self.block_depth += 1;
                        i += o + 2;
                    }
                    (_, Some(c)) => {
                        push(
                            &chars[i..i + c + 2].iter().collect::<String>(),
                            Tok::Comment,
                            &mut out,
                        );
                        self.block_depth -= 1;
                        i += c + 2;
                        if self.block_depth == 0 {
                            continue; // хвост строки — обычный разбор
                        }
                    }
                    (None, None) => {
                        push(rest, Tok::Comment, &mut out);
                        return out; // вся строка — комментарий
                    }
                    // ветка закрыта условием guard (o < c или close == None)
                    (Some(_), None) => unreachable!(),
                }
                continue;
            }
            // строчный комментарий — до конца строки
            if lc.iter().any(|prefix| rest.starts_with(prefix)) {
                push(&plain, Tok::Plain, &mut out);
                plain.clear();
                push(rest, Tok::Comment, &mut out);
                return out;
            }
            // начало блочного комментария: маркер потребляется сразу —
            // иначе он встанет вложенным открытием в тот же скан
            if bcomment && rest.starts_with("/*") {
                push(&plain, Tok::Plain, &mut out);
                plain.clear();
                push("/*", Tok::Comment, &mut out);
                self.block_depth += 1;
                i += 2;
                continue;
            }
            // строки: "…" и '…' с \-экранированием (в shell и «'» и «"» равноправны).
            // В универсальном режиме апостроф внутри слова (don't, d'article) —
            // не открывающая кавычка: язык неизвестен, и текст может оказаться прозой
            if chars[i] == '\'' && self.lang == Lang::Generic && i > 0 && is_word(&chars[i - 1]) {
                plain.push(chars[i]);
                i += 1;
                continue;
            }
            // время жизни Rust: 'a, 'static — не строка. «'x'» — литерал
            // одного знака, его оставляем ветке строк
            if chars[i] == '\'' && self.lang == Lang::Rust && i + 1 < chars.len() {
                let next = chars[i + 1];
                if next.is_alphabetic() || next == '_' {
                    let mut j = i + 1;
                    while j < chars.len() && (chars[j].is_alphanumeric() || chars[j] == '_') {
                        j += 1;
                    }
                    if !(j == i + 2 && chars.get(j) == Some(&'\'')) {
                        push(&plain, Tok::Plain, &mut out);
                        plain.clear();
                        let s: String = chars[i..j].iter().collect();
                        push(&s, Tok::Plain, &mut out);
                        i = j;
                        continue;
                    }
                }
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
            block_depth: usize::from(*in_block),
        };
        let out = h.highlight_line(line);
        *in_block = h.block_depth > 0;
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

    /// R11: время жизни Rust — не строка: «'a>(x: &'» не склеивалось в Str
    #[test]
    fn rust_lifetime_is_not_a_string() {
        let mut b = false;
        let out = kinds("fn f<'a>(x: &'a str) {}", Lang::Rust, &mut b);
        assert!(
            out.iter()
                .all(|(s, t)| *t != Tok::Str || s.starts_with('"')),
            "строки только в двойных кавычках: {out:?}"
        );
        // строк здесь нет вовсе: старый сканер склеивал «'a>(x: &'» в Str
        assert!(
            out.iter().all(|(_, t)| *t != Tok::Str),
            "нет строк: {out:?}"
        );
        // строка — единственная, и она в двойных кавычках
        let strs: String = out
            .iter()
            .filter(|(_, t)| *t == Tok::Str)
            .map(|(s, _)| s.as_str())
            .collect();
        assert_eq!(strs, "", "{out:?}");
        // литерал одного знака остаётся строкой
        let out = kinds("let c = 'x';", Lang::Rust, &mut b);
        assert!(
            out.iter().any(|(s, t)| s == "'x'" && *t == Tok::Str),
            "{out:?}"
        );
        // экранный литерал тоже
        let out = kinds("let n = '\\n';", Lang::Rust, &mut b);
        assert!(
            out.iter().any(|(s, t)| s == "'\\n'" && *t == Tok::Str),
            "{out:?}"
        );
        // длинное время жизни: строки нет, весь текст — plain
        let out = kinds("&'static x", Lang::Rust, &mut b);
        assert!(out.iter().all(|(_, t)| *t != Tok::Str), "{out:?}");
    }

    /// R11: блочные комментарии Rust вкладываются — let внутри вложенного
    /// блока остаётся комментарием
    #[test]
    fn rust_block_comments_nest() {
        let mut b = false;
        let out = kinds("/* outer /* nested */ let t = 0; */", Lang::Rust, &mut b);
        assert!(
            out.iter().all(|(_, t)| *t == Tok::Comment),
            "вся строка — комментарий: {out:?}"
        );
        assert!(!b, "оба блока закрыты");
        // в C вложенности нет: блок кончается на первой */, хвост — код
        let out = kinds("/* outer /* nested */ let t = 0; */", Lang::C, &mut b);
        assert!(
            out.iter().any(|(_, t)| *t != Tok::Comment),
            "в C после первой */ — код: {out:?}"
        );
        assert!(!b, "в C флаг сброшен первой парой");
        // глубина тянется между строками: три открытия, одно закрытие —
        // let на следующей строке всё ещё внутри комментария
        let mut h = Highlighter::new(Lang::Rust);
        let _ = h.highlight_line("/* a /* b /* c */");
        assert_eq!(h.block_depth, 2, "три открытия минус одно закрытие");
        let out = h.highlight_line("*/ let");
        assert!(out.iter().all(|(_, t)| *t == Tok::Comment), "{out:?}");
        assert_eq!(h.block_depth, 1);
        let out = h.highlight_line("*/ x = 1");
        assert!(
            out.iter().any(|(s, t)| s.contains("x") && *t == Tok::Plain),
            "после последнего закрытия — код: {out:?}"
        );
        assert_eq!(h.block_depth, 0);
    }

    /// R11: универсальный режим комментирует и //, и #
    #[test]
    fn generic_comments_both_prefixes() {
        let mut b = false;
        let out = kinds("// if 3", Lang::Generic, &mut b);
        assert_eq!(out, vec![("// if 3".to_string(), Tok::Comment)], "{out:?}");
        let out = kinds("# 12", Lang::Generic, &mut b);
        assert_eq!(out, vec![("# 12".to_string(), Tok::Comment)], "{out:?}");
        // как в shell: «#» после пробела начинает комментарий
        let out = kinds("x # y", Lang::Generic, &mut b);
        assert!(
            out.iter().any(|(s, t)| s == "# y" && *t == Tok::Comment),
            "{out:?}"
        );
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

#[cfg(test)]
mod dbg_tmp {
    use super::*;
    #[test]
    fn dbg_depth() {
        let mut h = Highlighter::new(Lang::Rust);
        let out = h.highlight_line("/* outer /* nested */ let t = 0; */");
        eprintln!("segs={out:?} depth={}", h.block_depth);
        let _ = std::io::Write::flush(&mut std::io::stderr());
    }
}
