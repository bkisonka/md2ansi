//! Чистка текста подписей, общий для всех типов диаграмм: сущности mermaid,
//! `<br/>` — перенос строки, акценты разметки убраны.

/// кавычки вокруг всего текста
pub(crate) fn quoted(s: &str) -> Option<&str> {
    if s.len() > 1 && s.starts_with('"') {
        s[1..].strip_suffix('"')
    } else {
        None
    }
}

/// текст фигуры или подписи: сущности mermaid, `<br/>` — перенос строки,
/// акценты разметки (`**`, `` ` ``) убраны
pub(crate) fn clean_label(text: &str) -> String {
    let t = text.trim();
    let t = quoted(t).unwrap_or(t);
    let mut out = String::with_capacity(t.len());
    let chars: Vec<char> = t.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        if matches!(chars[i], '#' | '&') {
            if let Some((ch, len)) = entity(&chars[i..]) {
                out.push(ch);
                i += len;
                continue;
            }
        }
        if chars[i] == '<' && br_len(&chars[i..]) > 0 {
            out.push('\n');
            i += br_len(&chars[i..]);
            continue;
        }
        if chars[i..].starts_with(&['*', '*']) || chars[i] == '`' {
            i += if chars[i] == '*' { 2 } else { 1 };
            continue;
        }
        out.push(chars[i]);
        i += 1;
    }
    // `fa:имя-иконки текст`: иконку не нарисовать, остаётся текст;
    // одна иконка без текста остаётся как есть
    let words: Vec<&str> = out.split_whitespace().collect();
    if words.len() > 1 && words[0].starts_with("fa:") {
        return words[1..].join(" ");
    }
    out.lines()
        .map(|l| l.trim())
        .filter(|l| !l.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

/// длина `<br>`, `<br/>`, `<br />` в любом регистре — `<BR>`, `<bR/>` тоже;
/// 0 — это не перенос
fn br_len(s: &[char]) -> usize {
    if s.len() < 3
        || !s[..3]
            .iter()
            .zip(['<', 'b', 'r'])
            .all(|(a, b)| a.eq_ignore_ascii_case(&b))
    {
        return 0;
    }
    let mut i = 3;
    while i < s.len() && s[i] == ' ' {
        i += 1;
    }
    if i < s.len() && s[i] == '/' {
        i += 1;
    }
    if i < s.len() && s[i] == '>' {
        i + 1
    } else {
        0
    }
}

/// `#quot;`, `#amp;`, `#lt;`, `#gt;`, `#9829;`, `#x2665;`; то же через `&`
fn entity(s: &[char]) -> Option<(char, usize)> {
    let end = s.iter().position(|&c| c == ';')?;
    // `&#65;` — числовая запись через «&»: решётка после амперсанда — часть
    // имени, а не отдельный старт. Раньше имя получалось «#65», разбор
    // ломался, «&» оставался литералом, и рядом съедалась вторая запись
    let from = if s[0] == '&' && s.get(1) == Some(&'#') {
        2
    } else {
        1
    };
    let name: String = s[from..end].iter().collect();
    let ch = match name.as_str() {
        "quot" => '"',
        "amp" => '&',
        "lt" => '<',
        "gt" => '>',
        "apos" => '\'',
        _ => {
            let n = if let Some(hex) = name.strip_prefix('x').or_else(|| name.strip_prefix('X')) {
                u32::from_str_radix(hex, 16).ok()?
            } else {
                name.parse::<u32>().ok()?
            };
            char::from_u32(n)?
        }
    };
    Some((ch, end + 1))
}
