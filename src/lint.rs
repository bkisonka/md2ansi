//! Линтер разметки — верный порт md-editor.js:1064–1125.
//!
//! Проверки подавляются на строках внутри заборов кода (маска от парсера;
//! при несовпадении длины — линейный скан как в JS). Здесь же автофикс для
//! --fix (`fix`, в конце файла): пробел после решёток, закрывающая кавычка,
//! хвостовые пробелы, закрыватель незакрытого забора.

use crate::blocks::{fence_at, is_table_sep, split_cells, Mask};
use crate::tabs::Tabs;
use crate::util::{is_js_ws, js_trim, safe_href};

#[derive(Debug, Clone)]
pub struct LintIssue {
    /// 1-based номер строки
    pub line: usize,
    /// true — warn, false — error
    pub warn: bool,
    pub msg: String,
    pub fixable: bool,
}

fn strip_quote_prefixes(l: &str) -> &str {
    // ^(\s*> ?)* — подряд идущие группы «пробельные, «>», пробел»
    let mut s = l;
    'outer: loop {
        let b = s.as_bytes();
        let mut i = 0;
        while i < b.len() {
            let c = s[i..].chars().next().unwrap();
            if is_js_ws(c) {
                i += c.len_utf8();
            } else {
                break;
            }
        }
        if b.get(i) == Some(&b'>') {
            s = &s[i + 1..];
            if s.starts_with(' ') {
                s = &s[1..];
            }
            continue 'outer;
        }
        return s;
    }
}

/// Линейный скан заборов (fallback, если маска парсера не подошла).
/// Не знает про блоки кода с отступом: забор с отступом 4+ парсер считает
/// кодом, скан — обычной строкой (закреплено в `linear_scan_matches_mask`).
/// `closes_fence` тут не нужен: закрыватель проверяет `fence_candidate`.
fn linear_fence_scan(lines: &[&str], tabs: &Tabs) -> (Vec<bool>, bool) {
    let mut fenced = vec![false; lines.len()];
    let mut in_fence: Option<crate::blocks::Fence> = None;
    for (idx, l) in lines.iter().enumerate() {
        let bare = strip_quote_prefixes(l);
        if let Some(f) = &in_fence {
            fenced[idx] = true;
            // закрыватель: /^ {0,3}(`{3,}|~{3,})[ \t]*$/
            if let Some(cl) = fence_candidate(bare) {
                if cl.0 == f.ch && cl.1 >= f.len {
                    in_fence = None;
                }
            }
            continue;
        }
        if let Some(f) = fence_at(&tabs.expand(bare)) {
            in_fence = Some(f);
            fenced[idx] = true;
        }
    }
    (fenced, in_fence.is_some())
}

/// (символ, длина) закрывающего забора либо None.
fn fence_candidate(line: &str) -> Option<(u8, usize)> {
    let b = line.as_bytes();
    let mut j = 0;
    while j < 3 && b.get(j) == Some(&b' ') {
        j += 1;
    }
    let c = match b.get(j) {
        Some(&c @ (b'`' | b'~')) => c,
        _ => return None,
    };
    let mut n = 0;
    while b.get(j + n) == Some(&c) {
        n += 1;
    }
    if n < 3 {
        return None;
    }
    let mut k = j + n;
    while matches!(b.get(k), Some(b' ' | b'\t')) {
        k += 1;
    }
    if k == b.len() {
        Some((c, n))
    } else {
        None
    }
}

pub fn lint(text: &str, mask: &Mask, tabs: &Tabs) -> Vec<LintIssue> {
    let lines: Vec<&str> = text.split('\n').collect();
    let mut issues = Vec::new();
    // какие строки — внутри забора кода: из парсера, при его отсутствии — скан
    let (fenced, unclosed_fence) = if mask.fenced.len() == lines.len() {
        (mask.fenced.clone(), !mask.unclosed.is_empty())
    } else {
        linear_fence_scan(&lines, tabs)
    };

    for (idx, l) in lines.iter().enumerate() {
        let ln = idx + 1;
        if fenced[idx] {
            continue;
        }
        // хвостовые пробелы: не пустые и не ровно два пробела
        let tw_len = l.len() - l.trim_end_matches([' ', '\t']).len();
        if tw_len > 0 && &l[l.len() - tw_len..] != "  " {
            issues.push(LintIssue {
                line: ln,
                warn: true,
                msg: "Хвостовые пробелы (ровно два пробела в конце строки — это перенос)"
                    .to_string(),
                fixable: true,
            });
        }
        // экранированные кавычки (\`) — literal по спеке, в нечётность не играют
        let stripped = strip_escape_pairs(l);
        if stripped.matches('`').count() % 2 == 1 {
            issues.push(LintIssue {
                line: ln,
                warn: true,
                msg: "Нечётное число обратных кавычек".to_string(),
                fixable: true,
            });
        }
        // решётки, за которыми сразу идёт текст (не пробел и не решётка):
        // «#» в классе не даёт жадному подбору откатиться и ложно флаговать ## с пробелом
        if no_space_after_hash(l) {
            issues.push(LintIssue {
                line: ln,
                warn: false,
                msg: "Нет пробела после #".to_string(),
                fixable: true,
            });
        }
        // инлайн-ссылки [текст](адрес): угловая форма <…> разворачивается,
        // скобки и пустой адрес сами по себе ссылку битой не делают
        for url in inline_link_urls(l) {
            let url = url
                .strip_prefix('<')
                .and_then(|u| u.strip_suffix('>'))
                .map(str::to_string)
                .unwrap_or(url);
            if !url.is_empty() && !safe_href(&url) {
                issues.push(LintIssue {
                    line: ln,
                    warn: false,
                    msg: format!("Небезопасная или битая ссылка: {url}"),
                    fixable: false,
                });
            }
        }
    }
    if unclosed_fence {
        issues.push(LintIssue {
            line: lines.len(),
            warn: false,
            msg: "Незакрытый блок кода".to_string(),
            fixable: true,
        });
    }
    // детект таблицы как в парсере: заголовок содержит «|», разделитель той же длины
    let mut i = 0;
    while i < lines.len() {
        if fenced[i] {
            i += 1;
            continue;
        }
        if lines[i].contains('|')
            && i + 1 < lines.len()
            && is_table_sep(lines[i + 1])
            && split_cells(lines[i]).len() == split_cells(lines[i + 1]).len()
        {
            let cols = split_cells(lines[i]).len();
            let mut j = i + 2;
            while j < lines.len() && !js_trim(lines[j]).is_empty() && lines[j].contains('|') {
                if split_cells(lines[j]).len() != cols {
                    issues.push(LintIssue {
                        line: j + 1,
                        warn: true,
                        msg: "В строке таблицы другое число колонок".to_string(),
                        fixable: false,
                    });
                }
                j += 1;
            }
            i = j - 1;
        }
        i += 1;
    }
    issues
}

/// Удаление пар «\ любой символ» (JS \\.) — байтово достаточно:
/// после пары остаются только символы, среди которых считаем кавычки.
fn strip_escape_pairs(l: &str) -> String {
    let b = l.as_bytes();
    let mut out = String::with_capacity(l.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'\\' && i + 1 < b.len() {
            i += 2;
            continue;
        }
        let ch = l[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

/// /^ {0,3}#{1,6}[^ \t#]/
fn no_space_after_hash(l: &str) -> bool {
    let b = l.as_bytes();
    let mut j = 0;
    while j < 3 && b.get(j) == Some(&b' ') {
        j += 1;
    }
    let mut n = 0;
    while n < 6 && b.get(j + n) == Some(&b'#') {
        n += 1;
    }
    if n == 0 {
        return false;
    }
    match b.get(j + n) {
        Some(&c) => !matches!(c, b' ' | b'\t' | b'#'),
        None => false,
    }
}

/// /\[([^\]]+)\]\(([^)\s]*)\)/g — адреса инлайн-ссылок строки.
fn inline_link_urls(l: &str) -> Vec<String> {
    let b = l.as_bytes();
    let mut urls = Vec::new();
    let mut i = 0;
    while i < b.len() {
        if b[i] != b'[' {
            i += 1;
            continue;
        }
        // [^\]]+
        let Some(close) = l[i + 1..].find(']').map(|p| p + i + 1) else {
            break;
        };
        if close == i + 1 {
            i += 1;
            continue;
        }
        // метка не может содержать ']' — уже гарантировано поиском;
        // далее обязана быть '('
        if b.get(close + 1) != Some(&b'(') {
            i += 1;
            continue;
        }
        // ([^)\s]*)
        let mut k = close + 2;
        while k < b.len() {
            let c = b[k];
            if c == b')' {
                break;
            }
            if c < 128 && is_js_ws(c as char) {
                break;
            }
            k += 1;
        }
        if b.get(k) == Some(&b')') {
            urls.push(l[close + 2..k].to_string());
            i = k + 1;
        } else {
            i += 1;
        }
    }
    urls
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parser::MdParser;

    fn issues(text: &str) -> Vec<LintIssue> {
        let p = MdParser::new();
        let (_, mask) = p.parse_with_mask(text);
        lint(text, &mask, p.tabs())
    }

    #[test]
    fn trailing_spaces() {
        let is = issues("ок\n \nдва  \nтри   \n");
        // строка 2 « » — один пробел; строка 3 — ровно два (перенос, ок); 4 — три
        let lns: Vec<usize> = is.iter().map(|i| i.line).collect();
        assert_eq!(lns, vec![2, 4], "ровно два пробела — перенос, не ошибка");
        assert!(is.iter().all(|i| i.warn && i.fixable));
    }

    #[test]
    fn odd_backticks_and_hash() {
        let is = issues("`код\n#\n## ок\n###нет");
        let msgs: Vec<(usize, bool)> = is.iter().map(|i| (i.line, i.warn)).collect();
        assert_eq!(
            msgs,
            vec![(1, true), (4, false)],
            "нечётные кавычки и «###нет»"
        );
    }

    #[test]
    fn unsafe_links() {
        // угловая форма разворачивается: небезопасное содержимое всё равно флагуется
        let is = issues("[x](javascript:alert(1))\n[ok](/url)\n[угловая](<javascript:y>)");
        let errs: Vec<&LintIssue> = is.iter().filter(|i| !i.warn).collect();
        assert_eq!(errs.len(), 2, "строки 1 и 3");
        assert_eq!(errs[0].line, 1);
        assert_eq!(errs[1].line, 3);
        // регулярка адреса останавливается на первой «)» — как в JS
        assert!(errs[0].msg.contains("javascript:alert"));
    }

    #[test]
    fn fence_mask_and_unclosed() {
        let is = issues("```js\n  #нет   \n```\nтекст  ");
        // строка 2 внутри забора — не проверяется
        assert!(is.iter().all(|i| i.line != 2));
        let is2 = issues("```js\nнезакрыт");
        assert_eq!(is2.len(), 1);
        assert_eq!(is2[0].line, 2, "незакрытый забор — на последней строке");
        assert!(!is2[0].warn);
    }

    #[test]
    fn linear_scan_matches_mask() {
        // пустая маска (другая длина) включает линейный скан заборов —
        // на обычных текстах он даёт те же результаты, что и маска парсера
        let p = MdParser::new();
        for text in [
            "```js\n  #нет   \n```\n#нет\n",
            "> ```\n> #нет\n> ```\n#нет\n",
            "```\nнезакрыт\n",
            "~~~\n#нет\n~~~\n#нет\n",
            "```js\n#нет\n```\nтекст  ",
            "#нет\n",
        ] {
            let (_, mask) = p.parse_with_mask(text);
            let via_mask = lint(text, &mask, p.tabs());
            let via_scan = lint(text, &Mask::default(), p.tabs());
            assert_eq!(format!("{via_mask:?}"), format!("{via_scan:?}"), "{text:?}");
        }
        // известное расхождение: забор с отступом 4+ для парсера — блок кода
        // (строки не проверяются), для скана — обычный текст, и обе линии
        // забора получают ложное «нечётное число кавычек». На практике fallback
        // не срабатывает: маска всегда от парсера того же текста.
        let text = "    ```\n    #нет\n    ```\n";
        let (_, mask) = p.parse_with_mask(text);
        assert!(lint(text, &mask, p.tabs()).is_empty());
        let scan = lint(text, &Mask::default(), p.tabs());
        let lines: Vec<usize> = scan.iter().map(|i| i.line).collect();
        assert_eq!(lines, vec![1, 3]);
    }

    #[test]
    fn table_columns() {
        let is = issues("| a | b |\n|---|---|\n| 1 |\n| 1 | 2 |");
        let warns: Vec<usize> = is.iter().filter(|i| i.warn).map(|i| i.line).collect();
        assert_eq!(warns, vec![3], "короткая строка таблицы");
    }

    #[test]
    fn escaped_backtick_not_counted() {
        let is = issues("`код \\` внутри`");
        assert!(is.is_empty(), "парные кавычки с экранированной внутри");
    }

    #[test]
    fn quote_prefix_fence() {
        // забор внутри цитаты: строка «#нет» внутри — не проверяется
        let text = "> ```\n> #нет\n> ```\n";
        let is = issues(text);
        assert!(
            is.iter().all(|i| i.line != 2),
            "строка внутри забора цитаты"
        );
    }
}

/* ===== Автофикс — верный порт _applyFixes (md-editor.js:1526–1571) ===== */

/// `^\s*(`{3,}|~{3,})` на строке после снятия префиксов цитат.
fn fence_marker_ahead(bare: &str) -> bool {
    let b = bare.as_bytes();
    let mut i = 0;
    while i < b.len() {
        let c = bare[i..].chars().next().unwrap();
        if is_js_ws(c) {
            i += c.len_utf8();
        } else {
            break;
        }
    }
    match b.get(i) {
        Some(&c @ (b'`' | b'~')) => {
            let mut n = 0;
            while b.get(i + n) == Some(&c) {
                n += 1;
            }
            n >= 3
        }
        _ => false,
    }
}

/// `^(\s*(?:> ?)*)(`{3,}|~{3,})` — (префикс контейнера, маркер забора).
fn fence_open_prefix(l: &str) -> Option<(String, String)> {
    let b = l.as_bytes();
    let mut i = 0;
    loop {
        // \s*
        while i < b.len() {
            let c = l[i..].chars().next().unwrap();
            if is_js_ws(c) {
                i += c.len_utf8();
            } else {
                break;
            }
        }
        // (> ?)*
        if b.get(i) == Some(&b'>') {
            i += 1;
            if b.get(i) == Some(&b' ') {
                i += 1;
            }
            continue;
        }
        break;
    }
    match b.get(i) {
        Some(&c @ (b'`' | b'~')) => {
            let start = i;
            while b.get(i) == Some(&c) {
                i += 1;
            }
            if i - start >= 3 {
                Some((l[..start].to_string(), l[start..i].to_string()))
            } else {
                None
            }
        }
        _ => None,
    }
}

/// Вставка пробела после всей серии решёток: `^ {0,3}(#{1,6})(?=[^ \t#])` → `$1 `.
fn insert_space_after_hashes(l: &str) -> String {
    let b = l.as_bytes();
    let mut j = 0;
    while j < 3 && b.get(j) == Some(&b' ') {
        j += 1;
    }
    let mut n = j;
    while n < 6 && b.get(n) == Some(&b'#') {
        n += 1;
    }
    if n == j || (n >= 6 && b.get(n) == Some(&b'#')) {
        // серии решёток не было (или больше шести — не заголовок)
        return l.to_string();
    }
    if matches!(b.get(n), Some(&c) if c != b' ' && c != b'\t' && c != b'#') {
        let mut out = String::with_capacity(l.len() + 1);
        out.push_str(&l[..n]);
        out.push(' ');
        out.push_str(&l[n..]);
        out
    } else {
        l.to_string()
    }
}

#[allow(clippy::needless_range_loop)] // индексная запись в lines — как в JS-порте
/// Автоисправление разметки: пробел после решёток, добор кавычки,
/// нормализация хвостовых пробелов (ровно два = жёсткий перенос),
/// закрыватель незакрытого забора с его префиксом.
pub fn fix(text: &str) -> String {
    let mut lines: Vec<String> = text.split('\n').map(str::to_string).collect();
    let mut in_fence = false;
    // закрыватель повторяет префикс открывателя: отступ и маркеры цитат
    // определяют контейнер, тот же символ и длина закрывают именно его
    let mut fence_closer = String::from("```");
    for idx in 0..lines.len() {
        let l0 = lines[idx].clone();
        // как и в линтере: забор внутри цитаты ("> ```") — тоже граница блока
        if fence_marker_ahead(strip_quote_prefixes(&l0)) {
            if !in_fence {
                if let Some((pfx, mark)) = fence_open_prefix(&l0) {
                    fence_closer = pfx + &mark;
                }
            }
            in_fence = !in_fence;
            continue;
        }
        if in_fence {
            continue;
        }
        let mut l = l0.clone();
        let mut changed = false;
        // пробел вставляется после всей серии решёток — уровень сохраняется
        if no_space_after_hash(&l) {
            l = insert_space_after_hashes(&l);
            changed = true;
        }
        // в отличие от линтера — считаются ВСЕ кавычки строки (как в JS)
        if l.matches('`').count() % 2 == 1 {
            l.push('`');
            changed = true;
        }
        let trailing = l.len() - l.trim_end_matches([' ', '\t']).len();
        if trailing > 0 {
            let head = &l[..l.len() - trailing];
            let tail = &l[l.len() - trailing..];
            // два пробела в конце — жёсткий перенос по CommonMark: ровно два
            l = if tail.contains("  ") {
                format!("{head}  ")
            } else {
                head.to_string()
            };
            changed = true;
        }
        if changed {
            lines[idx] = l;
        }
    }
    if in_fence {
        // завершающий \n даёт пустой последний элемент — закрыватель ставим
        // сразу после содержимого, сохраняя исходный хвостовой перевод строки
        let mut trailing_nl = false;
        if lines.len() > 1 && lines.last().is_some_and(|l| l.is_empty()) {
            lines.pop();
            trailing_nl = true;
        }
        lines.push(fence_closer);
        if trailing_nl {
            lines.push(String::new());
        }
    }
    lines.join("\n")
}

#[cfg(test)]
mod fix_tests {
    use super::*;

    #[test]
    fn heading_space() {
        assert_eq!(fix("#нет"), "# нет");
        assert_eq!(fix("###нет"), "### нет");
        assert_eq!(fix("######нет"), "###### нет");
        assert_eq!(fix("## ок"), "## ок", "с пробелом не трогается");
        assert_eq!(
            fix("#######нет"),
            "#######нет",
            "семь решёток — не заголовок"
        );
        assert_eq!(fix("#"), "#");
        assert_eq!(fix("x #нет"), "x #нет", "не в начале строки");
    }

    #[test]
    fn backtick_completion() {
        assert_eq!(fix("`код"), "`код`");
        assert_eq!(fix("`код`"), "`код`", "парные не трогаются");
        assert_eq!(
            fix("a`b`c`"),
            "a`b`c``",
            "три кавычки → нечёт → дописывается одна"
        );
        // внутри забора кавычки не считаются
        assert_eq!(fix("```\n`код\n```"), "```\n`код\n```");
    }

    #[test]
    fn trailing_whitespace() {
        assert_eq!(fix("три   "), "три  ", "2+ пробела → ровно два (перенос)");
        assert_eq!(fix("два  "), "два  ", "уже ровно два — не трогается");
        assert_eq!(fix("один "), "один", "один пробел — убрать");
        assert_eq!(fix("таб\t"), "таб", "таб — убрать");
        assert_eq!(fix("пр \t "), "пр", "нет двух подряд пробелов — убрать");
    }

    #[test]
    fn unclosed_fence() {
        assert_eq!(fix("```js\nкод"), "```js\nкод\n```");
        assert_eq!(
            fix("~~~\nx"),
            "~~~\nx\n~~~",
            "символ закрывателя — как у открывателя"
        );
        // префикс цитаты повторяется
        assert_eq!(fix("> ```\n> x"), "> ```\n> x\n> ```");
        // длина закрывателя — не меньше открывающей
        assert_eq!(fix("````\nx"), "````\nx\n````");
        // хвостовой \n сохраняется
        assert_eq!(fix("```\nx\n"), "```\nx\n```\n");
        // содержимое внутри не чинится
        assert_eq!(fix("```\n#нет  x\n"), "```\n#нет  x\n```\n");
    }

    #[test]
    fn fence_inside_quote_is_boundary() {
        // «> ```» открывает забор цитаты: строки до закрывателя не чинятся
        assert_eq!(
            fix("> текст\n> ```\n> #нет\n> ```\nконец  "),
            "> текст\n> ```\n> #нет\n> ```\nконец  "
        );
    }

    #[test]
    fn multiple_fixes_one_line() {
        assert_eq!(fix("#нет `x"), "# нет `x`");
    }
}
