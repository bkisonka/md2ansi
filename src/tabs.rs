//! Табы (md-editor.js:538–569): в структурных позициях раскрываются до
//! ближайшей таб-стопки (колонки по 4), в остальной строке сохраняются как
//! есть (внутри кода табы остаются табами). Структурная зона продолжается
//! после «>» и маркеров списка/заголовка.
//!
//! Кэш на один вызов parseMarkdown: одни и те же строки раскрываются на
//! каждом уровне рекурсии списков/цитат, без кэша разбор глубоких
//! документов квадратичен.

use std::cell::RefCell;
use std::collections::HashMap;

#[derive(Default)]
pub struct Tabs {
    cache: RefCell<HashMap<String, String>>,
}

impl Tabs {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn expand(&self, line: &str) -> String {
        if let Some(hit) = self.cache.borrow().get(line) {
            return hit.clone();
        }
        let out = expand_uncached(line);
        self.cache
            .borrow_mut()
            .insert(line.to_string(), out.clone());
        out
    }

    pub fn reset(&self) {
        self.cache.borrow_mut().clear();
    }
}

/// Длина структурного маркера в начале `s`: одиночный `[-*+#]` или
/// 1–9 цифр с последующей `.`/`)` (с откатом, как жадная регулярка).
fn structural_marker_len(s: &str) -> Option<usize> {
    let b = s.as_bytes();
    match b.first()? {
        b'-' | b'*' | b'+' | b'#' => return Some(1),
        c if c.is_ascii_digit() => {}
        _ => return None,
    }
    let mut r = 0;
    while r < b.len() && b[r].is_ascii_digit() {
        r += 1;
    }
    // \d{1,9}: если цифр больше 9, любая попытка упирается в цифру — совпадения нет
    if (1..=9).contains(&r) && matches!(b.get(r), Some(b'.' | b')')) {
        return Some(r + 1);
    }
    None
}

fn expand_uncached(line: &str) -> String {
    let b = line.as_bytes();
    let mut out = String::with_capacity(line.len());
    let mut col: usize = 0;
    let mut i: usize = 0;
    let struct_zone = true;
    while i < b.len() {
        let c = b[i];
        if c == b' ' {
            out.push(' ');
            col += 1;
            i += 1;
            continue;
        }
        if c == b'\t' {
            let n = 4 - (col % 4);
            for _ in 0..n {
                out.push(' ');
            }
            col += n;
            i += 1;
            continue;
        }
        if struct_zone {
            if c == b'>' {
                // после «>» структурная зона продолжается
                out.push('>');
                col += 1;
                i += 1;
                continue;
            }
            if let Some(len) = structural_marker_len(&line[i..]) {
                out.push_str(&line[i..i + len]);
                col += len;
                i += len;
                continue;
            }
            // структурная зона кончилась; хвост копируется дословно (как в JS,
            // где присваивание struct=false тоже не читается)
        }
        out.push_str(&line[i..]);
        return out;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn structural_expansion() {
        // '>' продолжает зону, таб после него — до стопки
        assert_eq!(
            expand_uncached(">\tfoo\tbar"),
            ">\u{20}\u{20}\u{20}foo\tbar"
        );
        // маркер списка: '-' структурный, после пробела таб-стопка (кол 2 → 2 пробела)
        assert_eq!(expand_uncached("- \tfoo"), "- \u{20}\u{20}foo");
        // 4 пробела + таб: колонка 4, таб → 4 пробела
        assert_eq!(expand_uncached("    \tx"), "        x");
        // нумерованный маркер «10.» структурный (кол 3 → 1 пробел)
        assert_eq!(expand_uncached("10.\tfoo"), "10. foo");
        // «1234567890.» — 10 цифр, маркера нет: неструктурная зона сразу
        assert_eq!(expand_uncached("1234567890.\tx"), "1234567890.\tx");
        // '#' — структурный
        assert_eq!(expand_uncached("#\thead"), "#\u{20}\u{20}\u{20}head");
        // пустая и полностью табовая строки
        assert_eq!(expand_uncached(""), "");
        assert_eq!(expand_uncached("\t"), "    ");
    }

    #[test]
    fn cache_returns_same_result() {
        let t = Tabs::new();
        let a = t.expand(">\tx");
        let b = t.expand(">\tx");
        assert_eq!(a, b);
        assert_eq!(a, ">\u{20}\u{20}\u{20}x");
    }
}
