//! Линтер разметки — верный порт md-editor.js:1064–1125.
//!
//! Проверки подавляются на строках внутри заборов кода и блоков формул.
//! Какие строки внутри — знает только парсер, поэтому маска берётся у него
//! (`MdParser::parse_with_mask` этого же текста), а строки делятся тем же
//! правилом концов строк (`util::normalize_eol`). Запасного линейного скана
//! нет: он расходился с парсером и выдавал ложные срабатывания, а обучать его —
//! плодить второй парсер. По той же причине у парсера берётся и знание о
//! формулах: где непарный `$` и где незакрытый `$$` — решает инлайн-разбор
//! абзаца целиком, построчная проверка видела бы «незакрытые» с обеих сторон
//! формулы, пересекающей строки.
//!
//! Здесь же автофикс для --fix (`fix`, в конце файла): пробел после решёток,
//! закрывающая кавычка, хвостовые пробелы, закрыватель незакрытого забора,
//! закрывающая `$$` незакрытого блока формулы.

use std::collections::{HashMap, HashSet};

use crate::blocks::{is_table_sep, split_cells, Mask, Unpaired};
use crate::util::{is_js_ws, js_trim, normalize_eol, safe_href};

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

/// `mask` — от `MdParser::parse_with_mask` этого же текста.
pub fn lint(text: &str, mask: &Mask) -> Vec<LintIssue> {
    // строки — те же, что разбирал парсер (CRLF и одинокий CR — концы строк):
    // иначе номера строк уедут от маски заборов
    let normalized = normalize_eol(text);
    let lines: Vec<&str> = normalized.split('\n').collect();
    let mut issues = Vec::new();

    // формулы: где что — знает парсер, здесь сводка по строкам отчёта;
    // открыта `\[` — закрывающая в сообщении и автофиксе та же, что открывала
    let unclosed_math: HashMap<usize, bool> = mask
        .unclosed_math
        .iter()
        .map(|&(open, _)| (open + 1, lines.get(open).is_some_and(|l| l.contains("\\["))))
        .collect();
    let (math_ticks, math_open_end) = inline_math_lines(mask);
    // строка → почему не закрылись `$`, не похожие на цену
    let mut dollars: HashMap<usize, Vec<Unpaired>> = HashMap::new();
    for &(line, reason, price) in &mask.unclosed_dollar {
        if !price {
            dollars.entry(line + 1).or_default().push(reason);
        }
    }

    for (idx, l) in lines.iter().enumerate() {
        let ln = idx + 1;
        // непарный `$`: формула выглядит закрытой — сказать, почему она
        // не распознана; иначе это и правда одинокий доллар
        if let Some(reasons) = dollars.get(&ln) {
            issues.push(LintIssue {
                line: ln,
                warn: true,
                msg: dollar_msg(reasons).to_string(),
                fixable: false,
            });
        }
        if let Some(&bracket) = unclosed_math.get(&ln) {
            issues.push(LintIssue {
                line: ln,
                warn: false,
                msg: if bracket {
                    "Незакрытый блок формулы (\\[)"
                } else {
                    "Незакрытый блок формулы ($$)"
                }
                .to_string(),
                fixable: true,
            });
        }
        if mask.fenced.get(idx) == Some(&true) || mask.math.get(idx) == Some(&true) {
            continue;
        }
        // хвостовые пробелы: не пустые и не ровно два пробела; строка,
        // кончающаяся внутри инлайн-формулы, — не пробелы, а её содержимое
        let tw_len = l.len() - l.trim_end_matches([' ', '\t']).len();
        if tw_len > 0 && &l[l.len() - tw_len..] != "  " && !math_open_end.contains(&idx) {
            issues.push(LintIssue {
                line: ln,
                warn: true,
                msg: "Хвостовые пробелы (ровно два пробела в конце строки — это перенос)"
                    .to_string(),
                fixable: true,
            });
        }
        // экранированные кавычки (\`) — literal по спеке, в нечётность не играют;
        // кавычки внутри инлайн-формулы — её содержимое, тоже не считаются
        let stripped = strip_escape_pairs(l);
        let plain = stripped.matches('`').count();
        let in_math = math_ticks.get(&idx).map(|t| t.1).unwrap_or(0);
        if plain < in_math || plain % 2 != in_math % 2 {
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
    // строка открывателя, как у незакрытого блока формулы: `lines.len()` при
    // хвостовом переводе строки указывал на строку, которой в файле нет
    for &open in &mask.unclosed {
        issues.push(LintIssue {
            line: open + 1,
            warn: false,
            msg: "Незакрытый блок кода".to_string(),
            fixable: true,
        });
    }
    // детект таблицы как в парсере: заголовок содержит «|», разделитель той же длины
    let mut i = 0;
    while i < lines.len() {
        if mask.fenced.get(i) == Some(&true) || mask.math.get(i) == Some(&true) {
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

/// Сообщение о непарных `$` на строке. Если все они не закрылись по одной
/// причине, она и называется: формула выглядит закрытой, и «незакрытый
/// разделитель» для `$x $` или `$x$2` сбивает с толку.
fn dollar_msg(reasons: &[Unpaired]) -> &'static str {
    if reasons.iter().all(|&r| r == Unpaired::SpaceBefore) {
        "Формула не распознана: перед закрывающим `$` стоит пробел"
    } else if reasons.iter().all(|&r| r == Unpaired::DigitAfter) {
        "Формула не распознана: после закрывающего `$` стоит цифра"
    } else {
        "Незакрытый разделитель формулы ($)"
    }
}

/// Что дословные инлайн-зоны заняли на строках документа: строка → кавычки
/// внутри формул и код-спанов (все и без пар `\X`) и строки, кончающиеся
/// внутри такой зоны.
fn inline_math_lines(mask: &Mask) -> (HashMap<usize, (usize, usize)>, HashSet<usize>) {
    let mut ticks: HashMap<usize, (usize, usize)> = HashMap::new();
    let mut open_end = HashSet::new();
    // формулы и код-спаны считаются одинаково: их кавычки — содержимое
    for m in mask.inline_math.iter().chain(&mask.inline_code) {
        ticks
            .entry(m.line)
            .and_modify(|t| *t = (t.0 + m.ticks, t.1 + m.ticks_plain))
            .or_insert((m.ticks, m.ticks_plain));
        if m.open_end {
            open_end.insert(m.line);
        }
    }
    (ticks, open_end)
}

/// Удаление пар «\ любой символ» (JS `\\.`): после пары остаются только символы,
/// среди которых считаем кавычки. Шаг — по символам, а не по байтам: байтовый
/// шаг вставал в середину двухбайтового символа и паниковал на `\ж`.
pub(crate) fn strip_escape_pairs(l: &str) -> String {
    let mut out = String::with_capacity(l.len());
    let mut it = l.chars().peekable();
    while let Some(c) = it.next() {
        // одиночный хвостовой слеш остаётся: пары у него нет
        if c == '\\' && it.peek().is_some() {
            it.next();
            continue;
        }
        out.push(c);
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
        lint(text, &mask)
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
        // незакрытый забор — на строке открывателя: раньше был `lines.len()`,
        // то есть при хвостовом \n — строка, которой в файле нет
        let is2 = issues("```js\nнезакрыт");
        assert_eq!(is2.len(), 1);
        assert_eq!(is2[0].line, 1, "незакрытый забор — на строке открывателя");
        assert!(!is2[0].warn);
        let is3 = issues("```js\nкод\n");
        assert_eq!(is3.len(), 1);
        assert_eq!(is3[0].line, 1, "хвостовой \\n не сдвигает номер строки");
    }

    #[test]
    fn unclosed_fence_line_in_containers() {
        // в цитате и в пункте списка — та же строка документа
        let lns = |t: &str| issues(t).iter().map(|i| i.line).collect::<Vec<_>>();
        assert_eq!(lns("x\n\n> ```\n> код\n"), vec![3]);
        assert_eq!(lns("- ```\n  код\n"), vec![1]);
        assert_eq!(lns("x\n\n- a\n  ```\n  код\n"), vec![4]);
        // два незакрытых забора в разных контейнерах — две находки
        assert_eq!(lns("> ```\n> a\n\n~~~\nb\n"), vec![1, 4]);
    }

    #[test]
    fn fence_with_indent_is_code() {
        // отступ 4+ — блок кода по спеке: проверки внутри не идут
        let is = issues("    ```\n    #нет\n    ```\n");
        assert!(is.is_empty(), "{is:?}");
    }

    #[test]
    fn lone_cr_is_a_line_ending() {
        // концы строк — как у парсера (спека): одинокий CR делит текст на
        // строки, маска заборов совпадает с нумерацией строк отчёта
        assert!(
            issues("```\rкод `\r```\r").is_empty(),
            "код внутри забора не проверяется"
        );
        let is = issues("#нет\r\rтекст   \r");
        let lines: Vec<usize> = is.iter().map(|i| i.line).collect();
        assert_eq!(lines, vec![1, 3], "номера строк — по разбиению парсера");
    }

    #[test]
    fn table_columns() {
        let is = issues("| a | b |\n|---|---|\n| 1 |\n| 1 | 2 |");
        let warns: Vec<usize> = is.iter().filter(|i| i.warn).map(|i| i.line).collect();
        assert_eq!(warns, vec![3], "короткая строка таблицы");
    }

    /// Байтовый шаг в `strip_escape_pairs` вставал в середину двухбайтового
    /// символа: `a\жb` роняло --lint, `$a\ж$` — даже обычный рендер.
    #[test]
    fn strip_escape_pairs_survives_multibyte() {
        assert_eq!(strip_escape_pairs("a\\ж`b"), "a`b");
        assert_eq!(strip_escape_pairs("a\\"), "a\\", "хвостовой слеш остаётся");
        assert_eq!(strip_escape_pairs("\\`x"), "x");
        assert_eq!(strip_escape_pairs("ж\\⌘`"), "ж`");
    }

    /// Код-спан, пересекающий строки, — законная разметка: его кавычки линтер
    /// не считает, а хвостовой пробел на стыке — содержимое кода.
    #[test]
    fn multiline_code_span_is_not_odd() {
        assert!(issues("пример:\n`a\nb` конец\n").is_empty());
        assert!(issues("`a + \nb` и `c`\n").is_empty());
        assert!(issues("> `a\n> b`\n").is_empty(), "в цитате");
        assert!(issues("| `a\n| b` |\n").is_empty(), "в абзаце таблицы");
        // однострочный незакрытый спан — по-прежнему находка
        assert_eq!(issues("a `b\n").len(), 1);
        // и лишняя кавычка рядом с многострочным спаном тоже видна
        assert_eq!(issues("`a\nb` c `d\n").len(), 1);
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

    #[test]
    fn unclosed_dollar() {
        // три абзаца: в первых двух `$` без пары, в третьем — две формулы
        let is = issues("формула $x без пары\n\nвсё $y тоже\n\nпары $a$ и $b$ есть\n");
        let warns: Vec<usize> = is.iter().filter(|i| i.warn).map(|i| i.line).collect();
        assert_eq!(warns, vec![1, 3], "непарный `$` — warn на своей строке");
        assert!(
            is.iter().all(|i| !i.fixable),
            "добавить парный доллар автофикс не может"
        );
        assert!(is[0].msg.contains("формулы"), "{}", is[0].msg);
        // несколько непарных на одной строке — одна находка
        let is = issues("$x и $y\n");
        assert_eq!(is.len(), 1, "{is:?}");
        // формула пересекает строки абзаца: пара есть, находок нет
        assert!(issues("сумма $a +\nb$ равна\n").is_empty());
    }

    #[test]
    fn dollar_before_digit_is_a_price() {
        // `$` перед цифрой без пары — цена, а не оборванная формула
        assert!(issues("стоит $100 и $200, US$5 и CA$10\n").is_empty());
        // на строке есть и цена, и настоящий непарный доллар — warns о втором
        let is = issues("стоит $100, а переменная $x\n");
        assert_eq!(is.iter().map(|i| i.line).collect::<Vec<_>>(), vec![1]);
    }

    #[test]
    fn unclosed_dollar_line_is_of_the_opener() {
        // абзац, заголовок и текст ссылки: строка открывающего, не первой строки абзаца
        let text = "абзац\nпродолжается тут $x\n\n# Заголовок $y\n\n[ссылка $z](/url)\n";
        let lines: Vec<usize> = issues(text).iter().map(|i| i.line).collect();
        assert_eq!(lines, vec![2, 4, 6]);
    }

    #[test]
    fn unclosed_math_block() {
        // блок без закрывающей: error на строке открытия; содержимое — дословная
        // зона, его «#нет» и кавычка не проверяются
        let is = issues("$$\nx #нет `\n");
        assert_eq!(is.len(), 1, "{is:?}");
        assert_eq!((is[0].line, is[0].warn, is[0].fixable), (1, false, true));
        assert!(is[0].msg.contains("формулы"), "{}", is[0].msg);
        // в цитате строка открытия — та же, что в источнике
        let is = issues("текст\n\n> $$\n> y #нет\n");
        assert_eq!(
            is.iter().map(|i| (i.line, i.warn)).collect::<Vec<_>>(),
            vec![(3, false)]
        );
        // закрытый блок — находок нет
        assert!(issues("$$\nx #нет `\n$$\n").is_empty());
        assert!(issues("$$x #нет `$$\n").is_empty(), "однострочный блок");
        // закрытая пара, пересёкшая строки: одинокая `$$` закрывает её, а не
        // открывает блок — находок нет, кавычка внутри не считается
        assert!(issues("$$x = 1 #нет `\n$$\n").is_empty());
        assert!(issues("$$ x #нет `\n y $$\n").is_empty());
        // `$$` с текстом, не закрытый на строке, и без закрывающей дальше —
        // не блок: строка остаётся абзацем с непарным инлайн-`$$`, а одинокая
        // `$$` после пустой строки открывает незакрытый блок
        let is = issues("$$x = 1\n\n$$\n");
        assert_eq!(
            is.iter().map(|i| (i.line, i.warn)).collect::<Vec<_>>(),
            vec![(1, true), (3, false)]
        );
    }

    #[test]
    fn bracket_math_in_lint() {
        // незакрытый блок `\[` — error с его же разделителем
        let is = issues("x\n\\[\ny #нет `\n");
        assert_eq!(is.len(), 1, "{is:?}");
        assert_eq!((is[0].line, is[0].warn, is[0].fixable), (2, false, true));
        assert_eq!(is[0].msg, "Незакрытый блок формулы (\\[)");
        // закрытый блок и инлайн-формула — находок нет: кавычки внутри — содержимое
        assert!(issues("\\[x #нет `\n\\]\n").is_empty());
        assert!(issues("a \\(x #нет `\\) b\n").is_empty());
        // незакрытая инлайн-скобка — просто экранирование: линтер молчит,
        // иначе ругался бы на `\[не ссылка](/адрес)`
        assert!(issues("\\(x + y\n").is_empty());
        assert!(issues("\\[не ссылка](/адрес)\n").is_empty());
        assert!(
            issues("\\[x = 1\n").is_empty(),
            "без закрывающей на строке — не блок"
        );
    }

    #[test]
    fn dollars_in_code_are_not_math() {
        assert!(issues("`$x без пары`\n").is_empty(), "код-спан");
        assert!(issues("```\n$x без пары\n```\n").is_empty(), "забор");
        assert!(issues("    $x без пары\n").is_empty(), "блок с отступом");
        assert!(
            issues("\\$x без пары\n").is_empty(),
            "экранированный доллар"
        );
    }

    #[test]
    fn closed_looking_formulas_say_why() {
        // формула выглядит закрытой: «незакрытый разделитель» сбивает с толку
        let is = issues("значение $x + y $ велико\n");
        assert_eq!(
            is[0].msg,
            "Формула не распознана: перед закрывающим `$` стоит пробел"
        );
        let is = issues("пункты $a$1 и $b$2\n");
        assert_eq!(
            is[0].msg,
            "Формула не распознана: после закрывающего `$` стоит цифра"
        );
        // одинокий доллар — по-прежнему «незакрытый»
        let is = issues("переменная $x не задана\n");
        assert_eq!(is[0].msg, "Незакрытый разделитель формулы ($)");
        // на строке есть и одинокий, и «закрытый» — сообщение общее
        let is = issues("$x $ и $y\n");
        assert_eq!(is.len(), 1, "{is:?}");
        assert_eq!(is[0].msg, "Незакрытый разделитель формулы ($)");
    }

    #[test]
    fn inline_math_is_not_inspected() {
        // кавычка внутри формулы — её содержимое, а не незакрытый код-спан
        assert!(issues("Кавычка LaTeX $x`y$ в формуле.\n").is_empty());
        assert!(issues("$f'(x)$ и $``q''$\n").is_empty());
        // хвостовой пробел на строке, кончающейся внутри формулы, — часть
        // формулы: мягкий перенос в рендере и так даёт один пробел
        assert!(issues("Формула $a + \nb$ перенесена.\n").is_empty());
        // вне формулы — по-прежнему находки
        assert_eq!(issues("Формула $a$ здесь   \n").len(), 1);
        assert_eq!(issues("Кавычка $x`y$ и `код.\n").len(), 1);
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

/// Строки текста вместе с его концом строк: CRLF, LF или (если LF нет
/// вовсе) одинокий CR. В смешанном тексте одинокий CR остаётся внутри строки —
/// автофикс не должен переписывать концовки.
fn split_by_eol(text: &str) -> (&'static str, Vec<&str>) {
    if text.contains("\r\n") {
        ("\r\n", text.split("\r\n").collect())
    } else if text.contains('\n') || !text.contains('\r') {
        ("\n", text.split('\n').collect())
    } else {
        ("\r", text.split('\r').collect())
    }
}

/// Соответствие строк автофикса строкам парсера. Парсер делит текст по всем
/// концам строк (CRLF, LF, одинокий CR — `normalize_eol`), автофикс — только
/// по концовке файла, чтобы записать её же. В смешанном тексте одинокий CR
/// остаётся внутри строки автофикса, и одна строка автофикса охватывает
/// несколько строк парсера.
struct FixLines {
    /// строка парсера → строка автофикса, с которой она начинается
    /// (None — она начинается внутри строки автофикса, после одинокого CR)
    starts: Vec<Option<usize>>,
    /// строка автофикса → номер первой строки парсера, которую она охватывает
    first: Vec<usize>,
}

impl FixLines {
    fn new(lines: &[String], eol: &str) -> Self {
        let mut starts: Vec<Option<usize>> = Vec::with_capacity(lines.len());
        let mut first: Vec<usize> = Vec::with_capacity(lines.len());
        for (k, l) in lines.iter().enumerate() {
            first.push(starts.len());
            starts.push(Some(k));
            // одинокий CR — всегда конец строки для парсера и никогда для
            // автофикса; в режиме CR концовки файла уже разделили все
            let inner = if eol == "\r" {
                0
            } else {
                l.matches('\r').count()
            };
            for _ in 0..inner {
                starts.push(None);
            }
        }
        Self { starts, first }
    }

    /// Строка автофикса охватывает строку блока формулы: её содержимое
    /// дословное, чинить нельзя.
    fn in_math(&self, line: usize, mask: &Mask) -> bool {
        let from = self.first[line];
        let to = self
            .first
            .get(line + 1)
            .copied()
            .unwrap_or(self.starts.len());
        (from..to).any(|n| mask.math.get(n) == Some(&true))
    }

    /// Строку парсера автофикс умеет сделать началом строки файла: это
    /// нужно и открывателю (откуда берётся префикс), и закрывающей.
    fn line_start(&self, source_line: usize) -> Option<usize> {
        self.starts.get(source_line).copied().flatten()
    }

    /// Строка автофикса, в которую попадает строка парсера: та, где она
    /// начинается, а начавшаяся после одинокого CR — предыдущая.
    fn fix_line(&self, source_line: usize) -> Option<usize> {
        self.line_start(source_line).or_else(|| {
            self.starts[..source_line.min(self.starts.len())]
                .iter()
                .rev()
                .find_map(|s| *s)
        })
    }
}

/// Закрывающая строка незакрытого блока формулы: контейнерный префикс
/// строки-открывателя, в котором маркеры цитат сохранены, а остальное
/// (отступ, маркер списка) заменено пробелами той же ширины. `$$` (или `\]`
/// у блока, открытого `\[`) встаёт в ту же колонку, что и у открывателя, и
/// принадлежит тому же контейнеру (у цитаты — с её маркерами, у пункта
/// списка — с отступом содержимого).
fn math_closer(opener: &str) -> String {
    let (at, close) = match opener.rfind("\\[") {
        Some(at) => (at, "\\]"),
        None => (opener.rfind("$$").unwrap_or(0), "$$"),
    };
    let mut out = String::new();
    let mut col = 0usize;
    let mut after_quote = false;
    for ch in opener[..at].chars() {
        match ch {
            '>' => {
                out.push('>');
                col += 1;
                after_quote = true;
            }
            ' ' | '\t' if after_quote => {
                out.push(ch);
                col += if ch == '\t' { 4 - col % 4 } else { 1 };
                after_quote = false;
            }
            _ => {
                let w = if ch == '\t' {
                    4 - col % 4
                } else {
                    crate::width::char_width(ch).max(1)
                };
                out.push_str(&" ".repeat(w));
                col += w;
                after_quote = false;
            }
        }
    }
    out.push_str(close);
    out
}

#[allow(clippy::needless_range_loop)] // индексная запись в lines — как в JS-порте
/// Автоисправление разметки: пробел после решёток, добор кавычки,
/// нормализация хвостовых пробелов (ровно два = жёсткий перенос),
/// закрыватель незакрытого забора с его префиксом, закрывающая `$$`
/// незакрытого блока формулы. `mask` — от `MdParser::parse_with_mask` этого же
/// текста: блоки формул парсер знает, а линейный скан здесь — нет.
pub fn fix(text: &str, mask: &Mask) -> String {
    // правки вносятся в содержимое строки, концовки записываются те же:
    // с split('\n') строка CRLF кончалась на \r, и добираемая кавычка
    // вставала после него, ломая конец строки, а хвостовые пробелы не чинились
    let (eol, lines) = split_by_eol(text);
    let mut lines: Vec<String> = lines.into_iter().map(str::to_string).collect();
    let fix_lines = FixLines::new(&lines, eol);
    // инлайн-формулы — по строкам автофикса: кавычки внутри формулы не
    // добираются, концы строк внутри формулы не чистятся
    let (ticks, open_end) = inline_math_lines(mask);
    let mut math_ticks: HashMap<usize, (usize, usize)> = HashMap::new();
    for (line, t) in ticks {
        if let Some(k) = fix_lines.fix_line(line) {
            math_ticks
                .entry(k)
                .and_modify(|sum| *sum = (sum.0 + t.0, sum.1 + t.1))
                .or_insert(t);
        }
    }
    let math_open_end: HashSet<usize> = open_end
        .into_iter()
        .filter_map(|line| fix_lines.fix_line(line))
        .collect();
    let mut in_fence = false;
    // закрыватель повторяет префикс открывателя: отступ и маркеры цитат
    // определяют контейнер, тот же символ и длина закрывают именно его
    let mut fence_closer = String::from("```");
    for idx in 0..lines.len() {
        let l0 = lines[idx].clone();
        // строка блока формулы — дословная: не чинится и не переключает забор
        // («```» внутри формулы — её содержимое, а не ограждение кода)
        if fix_lines.in_math(idx, mask) {
            continue;
        }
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
        // в отличие от линтера — считаются ВСЕ кавычки строки (как в JS);
        // кавычки инлайн-формулы — её содержимое: одна внутри `$x`y$` —
        // не незакрытый код-спан, и добирать её не нужно
        let all = l.matches('`').count();
        let in_math = math_ticks.get(&idx).map(|t| t.0).unwrap_or(0);
        if all < in_math || all % 2 != in_math % 2 {
            l.push('`');
            changed = true;
        }
        let trailing = l.len() - l.trim_end_matches([' ', '\t']).len();
        if trailing > 0 && !math_open_end.contains(&idx) {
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
    // незакрытые блоки формул: закрывающая ставится сразу за блоком, с
    // контейнерным префиксом открывателя; с конца документа — чтобы более
    // ранние позиции не смещались. Блок, чья граница оказалась внутри строки
    // автофикса (одинокий CR в смешанном тексте), автофиксом не закрывается
    let mut closers: Vec<(usize, String)> = mask
        .unclosed_math
        .iter()
        .filter_map(|&(open, end)| {
            let opener = fix_lines.line_start(open)?;
            let at = if end >= fix_lines.starts.len() {
                lines.len()
            } else {
                fix_lines.line_start(end)?
            };
            Some((at, math_closer(&lines[opener])))
        })
        .collect();
    closers.sort_by_key(|closer| std::cmp::Reverse(closer.0));
    closers.dedup_by(|a, b| a.0 == b.0);
    for (mut at, closer) in closers {
        if at == lines.len() && lines.len() > 1 && lines.last().is_some_and(|l| l.is_empty()) {
            // хвостовой \n даёт пустую последнюю строку — закрывающая идёт
            // перед ней, концовка файла сохраняется
            at -= 1;
        }
        lines.insert(at, closer);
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
    lines.join(eol)
}

#[cfg(test)]
mod fix_tests {
    use crate::parser::MdParser;

    /// Автофикс с той маской, что даёт парсер этого текста (как в CLI).
    fn fix(text: &str) -> String {
        let (_, mask) = MdParser::new().parse_with_mask(text);
        super::fix(text, &mask)
    }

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

    #[test]
    fn crlf_is_preserved() {
        // правки — в содержимом строки, CRLF остаётся на месте: раньше
        // добираемая кавычка вставала ПОСЛЕ \r и ломала конец строки
        assert_eq!(
            fix("#нет\r\nтекст   \r\n`код\r\n"),
            "# нет\r\nтекст  \r\n`код`\r\n"
        );
        // закрыватель незакрытого забора получает ту же концовку
        assert_eq!(fix("```\r\nкод\r\n"), "```\r\nкод\r\n```\r\n");
        // без правок текст не меняется
        assert_eq!(
            fix("# заголовок\r\n\r\nтекст\r\n"),
            "# заголовок\r\n\r\nтекст\r\n"
        );
    }

    #[test]
    fn lone_cr_is_preserved() {
        assert_eq!(fix("#нет\rтекст   \r"), "# нет\rтекст  \r");
    }

    /// Многострочный код-спан — законная разметка: автофикс его не трогает
    /// (раньше `--fix --write` дописывал кавычки и менял смысл документа).
    #[test]
    fn multiline_code_span_is_verbatim() {
        let text = "пример:\n`a\nb` конец\n";
        assert_eq!(fix(text), text);
        assert_eq!(fix("`a + \nb`\n"), "`a + \nb`\n");
        assert_eq!(fix("> `a\n> b`\n"), "> `a\n> b`\n");
        // хвостовой пробел на стыке строк спана — содержимое кода
        assert_eq!(fix("`a   \nb`\n"), "`a   \nb`\n");
        // незакрытый однострочный — добирается, как и раньше
        assert_eq!(fix("a `b\n"), "a `b`\n");
    }

    #[test]
    fn inline_math_is_verbatim() {
        // кавычка внутри формулы не добирается, хвостовой пробел на стыке
        // строк формулы не чистится
        assert_eq!(
            fix("Кавычка $x`y$ в формуле.\n"),
            "Кавычка $x`y$ в формуле.\n"
        );
        assert_eq!(
            fix("Формула $a + \nb$ перенесена.\n"),
            "Формула $a + \nb$ перенесена.\n"
        );
        // остальная строка чинится
        assert_eq!(fix("#нет $x`y$\n"), "# нет $x`y$\n");
        assert_eq!(fix("$a$ здесь   \n"), "$a$ здесь  \n");
        // те же концовки строк, что и в остальном автофиксе
        assert_eq!(
            fix("Кавычка $x`y$ в формуле.\r\n"),
            "Кавычка $x`y$ в формуле.\r\n"
        );
        assert_eq!(fix("a\rb $x`y$\r"), "a\rb $x`y$\r");
        assert_eq!(fix("$a + \rb$\r"), "$a + \rb$\r");
    }

    #[test]
    fn math_block_is_verbatim() {
        // содержимое блока формулы не чинится: решётка, кавычка и пробелы —
        // часть формулы, а не ошибки разметки
        let text = "$$\nx #1 `a`   \n```\n$$\n#нет\n";
        assert_eq!(fix(text), "$$\nx #1 `a`   \n```\n$$\n# нет\n");
        // забор с отступа внутри формулы — не ограждение: лишнего закрывателя нет
        assert_eq!(fix("$$\n```\nx\n$$\n"), "$$\n```\nx\n$$\n");
        assert_eq!(fix("$$x #1 `$$\n"), "$$x #1 `$$\n", "однострочный блок");
    }

    #[test]
    fn unclosed_math_block() {
        assert_eq!(fix("$$\nx"), "$$\nx\n$$");
        // хвостовой \n сохраняется
        assert_eq!(fix("$$\nx\n"), "$$\nx\n$$\n");
        // закрывающая — сразу за содержимым, до хвостовых пустых строк
        assert_eq!(fix("$$\nx\n\n\n"), "$$\nx\n$$\n\n\n");
        // `$$` с текстом без закрывающей на строке — не блок, остаётся текстом
        assert_eq!(fix("$$x"), "$$x");
        // блок, открытый `\[`, закрывается `\]` — с тем же префиксом контейнера
        assert_eq!(fix("\\[\nx\n\n\n"), "\\[\nx\n\\]\n\n\n");
        assert_eq!(fix("> \\[\n> x"), "> \\[\n> x\n> \\]");
        assert_eq!(fix("- \\[\n  x #нет"), "- \\[\n  x #нет\n  \\]");
        assert_eq!(fix("\\[\r\nx\r\n"), "\\[\r\nx\r\n\\]\r\n");
        assert_eq!(fix("\\[x = 1"), "\\[x = 1", "не блок — не чинится");
    }

    #[test]
    fn unclosed_math_block_keeps_container() {
        // маркеры цитаты повторяются, маркер списка — отступом до колонки `$$`
        assert_eq!(fix("> $$\n> x"), "> $$\n> x\n> $$");
        assert_eq!(fix("> > $$\n> > x"), "> > $$\n> > x\n> > $$");
        assert_eq!(fix("- $$\n  x #нет"), "- $$\n  x #нет\n  $$");
        assert_eq!(fix("10. $$\n    x"), "10. $$\n    x\n    $$");
        assert_eq!(fix("> - $$\n>   x"), "> - $$\n>   x\n>   $$");
        // блок в пункте кончился вместе с пунктом — закрывающая внутри пункта
        assert_eq!(fix("- $$\n  x\n\n- b"), "- $$\n  x\n  $$\n\n- b");
    }

    #[test]
    fn unclosed_math_block_keeps_eol() {
        assert_eq!(fix("$$\r\nx\r\n"), "$$\r\nx\r\n$$\r\n");
        assert_eq!(fix("$$\rx\r"), "$$\rx\r$$\r");
        // смешанный текст: одинокий CR внутри строки автофикса не мешает
        // ни дословности блока, ни закрывающей
        assert_eq!(
            fix("a\rb\r\n$$\r\nx #нет\r\n"),
            "a\rb\r\n$$\r\nx #нет\r\n$$\r\n"
        );
    }
}
