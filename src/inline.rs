//! Инлайновый разбор (md-editor.js:204–503): сканер слева направо с узлами
//! text/html/delimiter и стеком акцентов на фикс-точке.
//!
//! M2-скелет: экранирования, entities, мягкие/жёсткие переносы.
//! Код-спаны, автоссылки, ссылки/картинки и акценты добавляются в M4 —
//! ветки размечены и на их месте пока литеральный текст (как в JS
//! поступают непарные разделители).

use crate::blocks::Refs;
use crate::entities::decode_entity;
use crate::unipunct::is_ascii_punct;
use crate::util::esc;

#[derive(Debug)]
enum Node {
    /// уже экранированный HTML-текст
    Text(String),
    /// готовый фрагмент (<code>, <a>, <br /> …)
    Html(String),
    /// серия разделителей акцентов
    Delim {
        ch: char,
        n: usize,
        can_open: bool,
        can_close: bool,
        oc: bool,
        cc: bool,
        orig: usize,
    },
}

#[inline]
fn is_special(b: u8) -> bool {
    matches!(b, b'\\' | b'`' | b'<' | b'_' | b'~' | b'[' | b'*' | b'&' | b'\n')
}

fn flush_text(nodes: &mut Vec<Node>, text: &mut String) {
    if !text.is_empty() {
        nodes.push(Node::Text(std::mem::take(text)));
    }
}

/// Усечение хвостовых пробелов/табов накопленного текста (JS /[ \t]+$/).
fn trim_trailing_sp(text: &mut String) {
    while text.ends_with(' ') || text.ends_with('\t') {
        text.pop();
    }
}

pub fn render_inline(raw: &str, refs: &Refs) -> String {
    render_inline_depth(raw, refs, 0)
}

pub fn render_inline_depth(raw: &str, _refs: &Refs, depth: usize) -> String {
    let _ = depth; // потребуется parseLinkAt в M4
    let mut nodes: Vec<Node> = Vec::new();
    let mut text = String::new();
    let mut delims = 0usize;
    let b = raw.as_bytes();
    let mut i = 0usize;
    while i < b.len() {
        let jump = (i..b.len()).find(|&j| is_special(b[j]));
        let Some(j) = jump else {
            text.push_str(&esc(&raw[i..]));
            i = b.len();
            continue;
        };
        if j > i {
            text.push_str(&esc(&raw[i..j]));
            i = j;
        }
        let c = b[i];
        // экранирование: обратный слэш + ASCII-пунктуация → literal
        if c == b'\\' && i + 1 < b.len() && is_ascii_punct_byte(b[i + 1]) {
            text.push_str(&esc(&raw[i + 1..i + 2]));
            i += 2;
            continue;
        }
        // entity: &name; / &#123; / &#x22; → символ; неизвестное — literal
        if c == b'&' {
            match decode_entity(&raw[i..]) {
                Some((repl, len)) => {
                    text.push_str(&esc(&repl));
                    i += len;
                }
                None => {
                    text.push_str("&amp;");
                    i += 1;
                }
            }
            continue;
        }
        // перевод строки: мягкий — \n, жёсткий — <br /> и \n
        if c == b'\n' {
            let mut bs = 0;
            let mut k = i;
            while k > 0 && b[k - 1] == b'\\' {
                bs += 1;
                k -= 1;
            }
            trim_trailing_sp(&mut text);
            // 2+ пробела в конце строки-источника или нечётный хвостовой слэш
            let mut sp = 0;
            let mut k = i;
            while k > 0 && b[k - 1] == b' ' {
                sp += 1;
                k -= 1;
            }
            if sp >= 2 || bs % 2 == 1 {
                if bs % 2 == 1 {
                    // слэш-маркер переноса не показывается
                    text.pop();
                }
                flush_text(&mut nodes, &mut text);
                nodes.push(Node::Html("<br />".into()));
            }
            text.push('\n');
            i += 1;
            continue;
        }
        // M4: код-спаны, автоссылки, ссылки/картинки, серии разделителей.
        // Пока — литеральный текст (ветки акцентов в JS тоже так заканчиваются).
        if c == b'`' {
            let mut n = 0;
            while b.get(i + n) == Some(&b'`') {
                n += 1;
            }
            text.push_str(&esc(&raw[i..i + n]));
            i += n;
            continue;
        }
        if c == b'<' {
            text.push_str("&lt;");
            i += 1;
            continue;
        }
        if c == b'[' {
            text.push('[');
            i += 1;
            continue;
        }
        if matches!(c, b'*' | b'_' | b'~') {
            let mut n = 0;
            while b.get(i + n) == Some(&c) {
                n += 1;
            }
            delims += 1;
            let _ = delims;
            text.push_str(&esc(&raw[i..i + n]));
            i += n;
            continue;
        }
        text.push_str(&esc(&raw[i..i + 1]));
        i += 1;
    }
    flush_text(&mut nodes, &mut text);
    resolve_delims(&mut nodes);
    nodes
        .iter()
        .map(|n| match n {
            Node::Text(s) => s.clone(),
            Node::Html(h) => h.clone(),
            Node::Delim { ch, n, .. } => esc(&ch.to_string().repeat(*n)),
        })
        .collect()
}

/// M4: стек акцентов. В скелете делителей нет — пустая операция.
fn resolve_delims(_nodes: &mut Vec<Node>) {}

#[inline]
fn is_ascii_punct_byte(b: u8) -> bool {
    b.is_ascii_punctuation()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn r(s: &str) -> String {
        render_inline(s, &Refs::default())
    }

    #[test]
    fn escapes_and_entities() {
        assert_eq!(r("a < b & c"), "a &lt; b &amp; c");
        assert_eq!(r("&amp; &nope; &#65;"), "&amp; &amp;nope; A");
        assert_eq!(r("x \\* y"), "x * y");
        assert_eq!(r("x \\ y"), "x \\ y", "слэш без пунктуации остаётся");
    }

    #[test]
    fn line_breaks() {
        assert_eq!(r("a\nb"), "a\nb", "мягкий перенос");
        assert_eq!(r("a  \nb"), "a<br />\nb", "жёсткий по двум пробелам");
        assert_eq!(r("a\\\nb"), "a<br />\nb", "жёсткий по слэшу");
        assert_eq!(r("a  b"), "a  b", "пробелы в середине строки сохраняются");
    }
}
