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

use std::collections::HashMap;

use crate::blocks::{is_table_sep, split_cells, Mask, Unpaired};
use crate::util::{is_js_ws, normalize_eol, safe_href};

#[derive(Debug, Clone)]
pub struct LintIssue {
    /// 1-based номер строки
    pub line: usize,
    /// true — warn, false — error
    pub warn: bool,
    pub msg: String,
    pub fixable: bool,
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
        // что на строке занимает дословная зона (формула, код-спан)
        let zones = zones_of(l, mask, idx);
        // хвостовые пробелы: не пустые и не ровно два пробела; строка,
        // кончающаяся внутри инлайн-формулы, — не пробелы, а её содержимое
        let tw_len = l.len() - l.trim_end_matches([' ', '\t']).len();
        if tw_len > 0 && &l[l.len() - tw_len..] != "  " && !zones.open_end {
            issues.push(LintIssue {
                line: ln,
                warn: true,
                msg: "Хвостовые пробелы (ровно два пробела в конце строки — это перенос)"
                    .to_string(),
                fixable: true,
            });
        }
        // кавычки вне дословных зон и без экранирования (\`): нечётное число —
        // незакрытый код-спан. Та же арифметика, что у автофикса: одна на обе
        let plain = strip_escape_pairs(l).matches('`').count();
        if plain.saturating_sub(zones.ticks) % 2 == 1 {
            issues.push(LintIssue {
                line: ln,
                warn: true,
                msg: "Нечётное число обратных кавычек".to_string(),
                fixable: true,
            });
        }
        // решётки, за которыми сразу идёт текст (не пробел и не решётка):
        // «#» в классе не даёт жадному подбору откатиться и ложно флаговать ## с пробелом;
        // решётка внутри формулы или кода — её содержимое, не заголовок
        if let Some(off) = heading_space_offset(l) {
            if !zones.covers(off) {
                issues.push(LintIssue {
                    line: ln,
                    warn: false,
                    msg: "Нет пробела после #".to_string(),
                    fixable: true,
                });
            }
        }
        // инлайн-ссылки [текст](адрес): угловая форма <…> разворачивается,
        // скобки и пустой адрес сами по себе ссылку битой не делают;
        // пример текста внутри код-спана — не ссылка
        for (at, url) in inline_link_urls(l) {
            if zones.covers(at) {
                continue;
            }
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
    for unclosed in &mask.unclosed {
        issues.push(LintIssue {
            line: unclosed.open + 1,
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
            // обход тела — как у рендера: строка без `|` — одна ячейка
            // (дополнится пустыми), конец — пустая строка или другой блок
            while j < lines.len() && !crate::blocks::stops_table(lines[j]) {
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

/// Что линтеру и автофиксу нельзя считать содержимым строки: кавычки
/// дословных зон (формулы, код-спаны — после снятия пар `\X`), признак
/// «строка кончается внутри зоны» и диапазоны зон в байтах строки.
struct Zones {
    ticks: usize,
    open_end: bool,
    ranges: Vec<(usize, usize)>,
}

impl Zones {
    /// Байт `at` внутри дословной зоны.
    fn covers(&self, at: usize) -> bool {
        self.ranges.iter().any(|&(a, b)| a <= at && at < b)
    }
}

/// Сводка дословных зон на строке `idx`. Фрагмент зоны ищется в содержимом
/// строки: у парсера оно могло быть очищено от префикса контейнера, поэтому
/// диапазон вычисляется по месту вхождения. Нашлись все вхождения — маски
/// стоят по ним; фрагмент не нашёлся (содержимое у парсера отличается, напр.
/// табы раскрыты) — строка маскируется целиком: пропуск проверки лучше порчи.
fn zones_of(body: &str, mask: &Mask, idx: usize) -> Zones {
    let mut zones = Zones {
        ticks: 0,
        open_end: false,
        ranges: Vec::new(),
    };
    let mut whole = false;
    for m in mask.inline_math.iter().chain(&mask.inline_code) {
        if m.line != idx {
            continue;
        }
        zones.ticks += m.ticks_plain;
        zones.open_end |= m.open_end;
        if m.text.is_empty() {
            continue;
        }
        let mut found = false;
        let mut from = 0;
        while let Some(p) = body[from..].find(&m.text) {
            let at = from + p;
            zones.ranges.push((at, at + m.text.len()));
            from = at + m.text.len();
            found = true;
        }
        whole |= !found;
    }
    if whole {
        zones.ranges = vec![(0, body.len())];
    }
    zones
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

/// /^ {0,3}#{1,6}[^ \t#]/ — смещение последней решётки серии, за которым
/// сразу идёт текст. Одна точка правды для линтера и автофикса: счёт решёток
/// ведётся поверх отступа, серия из семи и больше — не заголовок.
fn heading_space_offset(l: &str) -> Option<usize> {
    let b = l.as_bytes();
    let mut j = 0;
    while j < 3 && b.get(j) == Some(&b' ') {
        j += 1;
    }
    let mut n = j;
    while n - j < 6 && b.get(n) == Some(&b'#') {
        n += 1;
    }
    if n == j || b.get(n) == Some(&b'#') {
        // серии решёток не было или их больше шести — не заголовок
        return None;
    }
    match b.get(n) {
        Some(&c) if c != b' ' && c != b'\t' => Some(n - 1),
        _ => None,
    }
}

/// /\[([^\]]+)\]\(([^)\s]*)\)/g — адреса инлайн-ссылок строки с позицией '['.
fn inline_link_urls(l: &str) -> Vec<(usize, String)> {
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
            urls.push((i, l[close + 2..k].to_string()));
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
        // экранированная кавычка вне код-спана — literal: в нечётность не играет
        assert!(issues("literal \\`").is_empty());
        assert!(issues("цена \\`100\\`\n").is_empty());
        // внутри код-спана экранирований нет (спека): `` \` `` — содержимое кода,
        // спан закрывается на нём; хвостовая кавычка — незакрытый спан, он виден
        let is = issues("`код \\` внутри`");
        assert_eq!(is.len(), 1, "{is:?}");
        assert!(is[0].msg.contains("кавычек"));
        // та же строка с честной парой — находок нет
        assert!(issues("`код \\` внутри` конец`\n").is_empty());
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

/// Строки текста парами (содержимое, концовка); CRLF распознаётся раньше
/// одиноких CR и LF. В смешанном тексте каждая физическая строка — своя
/// пара, и индекс пары — строка парсера: `normalize_eol` делит текст по тем
/// же концовкам, маска дословных зон прикладывается без смещений.
fn lines_with_endings(text: &str) -> Vec<(&str, &str)> {
    let mut out = Vec::new();
    let b = text.as_bytes();
    let mut start = 0usize;
    let mut i = 0usize;
    while i < b.len() {
        let (skip, ending) = match b[i] {
            b'\r' if b.get(i + 1) == Some(&b'\n') => (2, "\r\n"),
            b'\r' => (1, "\r"),
            b'\n' => (1, "\n"),
            _ => {
                i += 1;
                continue;
            }
        };
        out.push((&text[start..i], ending));
        i += skip;
        start = i;
    }
    out.push((&text[start..], ""));
    out
}

/// Вставка пробела за последней решёткой серии (`at` от `heading_space_offset`):
/// уровень заголовка сохраняется.
fn insert_space_after_hashes(l: &str, at: usize) -> String {
    let mut out = String::with_capacity(l.len() + 1);
    out.push_str(&l[..at + 1]);
    out.push(' ');
    out.push_str(&l[at + 1..]);
    out
}

/// Префикс контейнера из начала строки-открывателя до колонки `at`: маркеры
/// цитат сохранены, остальное (отступ, маркер списка) заменено пробелами
/// той же экранной ширины. Закрыватель встаёт в ту же колонку, что и
/// открыватель, и принадлежит тому же контейнеру (у цитаты — с её маркерами,
/// у пункта списка — с отступом содержимого).
fn container_prefix(src: &str, at: usize) -> String {
    let mut out = String::new();
    let mut col = 0usize;
    let mut after_quote = false;
    for ch in src[..at].chars() {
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
    out
}

/// Закрывающая строка незакрытого блока формулы: `$$` (или `\]` у блока,
/// открытого `\[`) в колонке открывателя.
fn math_closer(opener: &str) -> String {
    let (at, close) = match opener.rfind("\\[") {
        Some(at) => (at, "\\]"),
        None => (opener.rfind("$$").unwrap_or(0), "$$"),
    };
    let mut out = container_prefix(opener, at);
    out.push_str(close);
    out
}

/// Закрывающая строка незакрытого забора: маркер того же знака и длины, что
/// у открывателя (парсер хранит оба), в колонке открывателя. `None` — маркер
/// в строке открывателя не найден: правка не вносится.
fn fence_closer(opener: &str, ch: u8, len: usize) -> Option<String> {
    let c = ch as char;
    let at = opener.find(c)?;
    let mark = c.to_string().repeat(len);
    if !opener[at..].starts_with(&mark) {
        return None;
    }
    Some(container_prefix(opener, at) + &mark)
}

/// Автоисправление разметки: пробел после решёток, добор кавычки,
/// нормализация хвостовых пробелов (ровно два = жёсткий перенос),
/// закрыватель незакрытого забора, закрывающая `$$` незакрытого блока
/// формулы. `mask` — от `MdParser::parse_with_mask` этого же текста: где
/// кончаются дословные зоны и незакрытые блоки, знает только парсер, —
/// своего линейного скана заборов здесь больше нет.
pub fn fix(text: &str, mask: &Mask) -> String {
    // правки вносятся в содержимое строк, концовки записываются те же:
    // CRLF, LF и одинокий CR остаются каждый своим
    let lines = lines_with_endings(text);
    let mut out: Vec<(String, String)> = lines
        .iter()
        .map(|&(b, e)| (b.to_string(), e.to_string()))
        .collect();

    for (idx, slot) in out.iter_mut().enumerate() {
        // дословная строка (забор кода, блок формулы) не чинится и не
        // переключает никаких заборов: «```» внутри формулы — её содержимое
        if mask.fenced.get(idx) == Some(&true) || mask.math.get(idx) == Some(&true) {
            continue;
        }
        let zones = zones_of(&slot.0, mask, idx);
        let mut l = std::mem::take(&mut slot.0);
        // пробел вставляется после всей серии решёток — уровень сохраняется;
        // решётка внутри формулы или код-спана — её содержимое, не заголовок
        if let Some(off) = heading_space_offset(&l) {
            if !zones.covers(off) {
                l = insert_space_after_hashes(&l, off);
            }
        }
        // кавычки вне дословных зон и без экранирования: нечётное число —
        // добирается одна. Та же арифметика, что у линтера: экранированная
        // кавычка — literal, одиночная внутри парных серий — содержимое кода
        let plain = strip_escape_pairs(&l).matches('`').count();
        if plain.saturating_sub(zones.ticks) % 2 == 1 {
            l.push('`');
        }
        let trailing = l.len() - l.trim_end_matches([' ', '\t']).len();
        if trailing > 0 && !zones.open_end {
            let head = &l[..l.len() - trailing];
            let tail = &l[l.len() - trailing..];
            // два пробела в конце — жёсткий перенос по CommonMark: ровно два
            l = if tail.contains("  ") {
                format!("{head}  ")
            } else {
                head.to_string()
            };
        }
        slot.0 = l;
    }
    // незакрытые блоки (заборы кода и формулы): закрыватель ставится сразу
    // за содержимым блока, с контейнерным префиксом открывателя; с конца
    // документа — чтобы более ранние позиции не смещались
    let mut closers: Vec<(usize, String, usize)> = Vec::new();
    for u in &mask.unclosed {
        let Some(&(opener, _)) = lines.get(u.open) else {
            continue;
        };
        let Some(closer) = fence_closer(opener, u.ch, u.len) else {
            continue;
        };
        closers.push((u.end.min(lines.len()), closer, u.open));
    }
    for &(open, end) in &mask.unclosed_math {
        let Some(&(opener, _)) = lines.get(open) else {
            continue;
        };
        closers.push((end.min(lines.len()), math_closer(opener), open));
    }
    closers.sort_by_key(|closer| std::cmp::Reverse(closer.0));
    closers.dedup_by(|a, b| a.0 == b.0);
    for (at, closer, open) in closers {
        if at == 0 {
            continue;
        }
        let last = at == out.len();
        if out[at - 1].1.is_empty() {
            // последняя строка файла без перевода: разделитель перед
            // закрывателем — концовка открывателя блока (как раньше делал join)
            let sep = match lines.get(open) {
                Some(&(_, e)) if !e.is_empty() => e,
                _ => "\n",
            };
            out[at - 1].1 = sep.to_string();
        }
        // закрыватель — отдельная строка с той же концовкой, что у соседа
        // сверху; в конце файла — последняя строка без своего перевода
        let closer_end = if last {
            String::new()
        } else {
            out[at - 1].1.clone()
        };
        out.insert(at, (closer, closer_end));
    }
    let mut result = String::with_capacity(text.len() + 16);
    for (b, e) in out {
        result.push_str(&b);
        result.push_str(&e);
    }
    result
}

#[cfg(test)]
mod fix_tests {
    use crate::parser::MdParser;

    /// Автофикс с той маской, что даёт парсер этого текста (как в CLI).
    fn fix(text: &str) -> String {
        let (_, mask) = MdParser::new().parse_with_mask(text);
        super::fix(text, &mask)
    }

    /// Отчёт линтера для того же текста.
    fn issues(text: &str) -> Vec<crate::lint::LintIssue> {
        let (_, mask) = MdParser::new().parse_with_mask(text);
        crate::lint::lint(text, &mask)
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

    /// F01: корректные блоки кода автофикс не меняет — границу блока знает
    /// парсер, а не второй линейный сканер.
    #[test]
    fn correct_code_blocks_are_verbatim() {
        // обычный закрытый забор: содержимое не правится, лишнего ограждения нет
        assert_eq!(fix("```py\n  #value\n```"), "```py\n  #value\n```");
        assert_eq!(
            fix("```py\n  #value\n```\n"),
            "```py\n  #value\n```\n",
            "с хвостовым переводом"
        );
        // тройные кавычки внутри четырёх — содержимое: закрыватель той же длины
        assert_eq!(fix("````\n```\nx\n```\n"), "````\n```\nx\n```\n````\n");
        // ~~~ внутри забора из кавычек — содержимое, а не граница
        assert_eq!(fix("```\n~~~\nx\n"), "```\n~~~\nx\n```\n");
        // кавычки внутри забора из тильд
        assert_eq!(fix("~~~\n`код\n~~~\n"), "~~~\n`код\n~~~\n");
        // блок с отступом — дословный: кавычка не добирается
        assert_eq!(fix("    foo `\n"), "    foo `\n");
        // содержимое забора в цитате тоже не правится
        assert_eq!(
            fix("> текст\n> ```\n> #нет  \n> ```\n"),
            "> текст\n> ```\n> #нет  \n> ```\n"
        );
        // ~~~-забор: закрыватель — из тильд, кавычка внутри — содержимое
        assert_eq!(fix("~~~\n```\nx\n"), "~~~\n```\nx\n~~~\n");
    }

    /// F01: закрыватель незакрытого забора встаёт в конец контейнера, а
    /// следующий за ним блок остаётся снаружи.
    #[test]
    fn unclosed_fence_closer_stays_in_container() {
        // цитата кончилась на пустой строке: закрыватель до неё, «#next» — снаружи
        let fixed = fix("> ```md\n> foo\n\n#next\n");
        assert_eq!(fixed, "> ```md\n> foo\n> ```\n\n# next\n");
        // линтер больше не сообщает о незакрытом заборе
        assert!(
            issues(&fixed)
                .iter()
                .all(|i| i.msg != "Незакрытый блок кода"),
            "{:?}",
            issues(&fixed)
        );
        // закрыватель до пустых строк конца документа
        assert_eq!(fix("```\nx\n\n\n"), "```\nx\n```\n\n\n");
        // в пункте списка закрыватель с отступом пункта
        assert_eq!(fix("- ```\n  код\n\n- b"), "- ```\n  код\n  ```\n\n- b");
        // два незакрытых забора (цитата и верхний уровень) — оба закрываются
        assert_eq!(
            fix("> ```\n> a\n\n~~~\nb\n"),
            "> ```\n> a\n> ```\n\n~~~\nb\n~~~\n"
        );
    }

    /// F02: автофикс не разрушает корректный код-спан и экранированные кавычки;
    /// линтер и автофикс считают кавычки одинаково.
    #[test]
    fn code_span_and_escapes_are_verbatim() {
        assert_eq!(
            fix("literal \\`"),
            "literal \\`",
            "экранированная — literal"
        );
        assert_eq!(
            fix("``a ` b``"),
            "``a ` b``",
            "одиночная кавычка внутри парных серий — содержимое"
        );
        assert_eq!(fix("`a` и `b`\n"), "`a` и `b`\n");
        // линтер на тех же входах молчит
        for text in ["literal \\`", "``a ` b``", "`a` и `b`\n"] {
            assert!(issues(text).is_empty(), "{text:?}");
        }
        // незакрытый однострочный спан — по-прежнему добирается
        assert_eq!(fix("a ``b"), "a ``b", "чётные серии не дополняются");
        assert_eq!(fix("a `b\n"), "a `b`\n");
    }

    /// F03: «#» внутри многострочной формулы или код-спана — их содержимое.
    #[test]
    fn hash_inside_literal_is_verbatim() {
        let text = "a $x\n#z\ny$\n";
        assert_eq!(fix(text), text, "решётка внутри формулы не правится");
        assert!(issues(text).is_empty());
        let text = "`start\n#text\nend`\n";
        assert_eq!(fix(text), text, "решётка внутри код-спана не правится");
        assert!(issues(text).is_empty());
        // пример ссылки внутри код-спана — не ссылка
        assert!(issues("`[a](javascript:x)`").is_empty());
        // настоящая ссылка по-прежнему видна
        assert_eq!(issues("[x](javascript:alert(1))\n").len(), 1);
        // снаружи решётка правится как раньше
        assert_eq!(fix("#нет $x$\n"), "# нет $x$\n");
    }

    /// F04: смешанные CRLF и LF — каждая физическая строка своя, маска и
    /// правки без смещений, концовки сохраняются.
    #[test]
    fn mixed_endings_are_aligned() {
        // раньше чинилась только «#one»: разбиение шло по одной концовке файла
        assert_eq!(
            fix("abc\r\n#one\n#two\r\n"),
            "abc\r\n# one\n# two\r\n",
            "обе решётки чинятся, концовки на месте"
        );
        // линтер видит обе строки
        let lns: Vec<usize> = issues("abc\r\n#one\n#two\r\n")
            .iter()
            .map(|i| i.line)
            .collect();
        assert_eq!(lns, vec![2, 3]);
        // дословная строка с чужой концовкой не чинится, соседняя — чинится
        assert_eq!(
            fix("a\n```\n#literal   \r\n```\n#next\n"),
            "a\n```\n#literal   \r\n```\n# next\n"
        );
        // хвостовые пробелы с CRLF нормализуются
        assert_eq!(fix("три   \r\n"), "три  \r\n");
    }

    /// Правка идемпотентна: повторный прогон ничего не меняет (входы F01–F04).
    #[test]
    fn fix_is_idempotent() {
        for text in [
            "```py\n  #value\n```\n",
            "literal \\`\n",
            "``a ` b``\n",
            "a $x\n#z\ny$\n",
            "abc\r\n#one\n#two\r\n",
            "> ```md\n> foo\n\n#next\n",
            "$$\nx\n\n\n",
            "  #####bad\n   ####bad\n",
        ] {
            let once = fix(text);
            let twice = fix(&once);
            assert_eq!(once, twice, "{text:?}");
            // правка с новой маской: после правки парсер видит те же зоны
            let (_, mask) = MdParser::new().parse_with_mask(&once);
            assert_eq!(
                super::fix(&once, &mask),
                once,
                "правка с новой маской: {once:?}"
            );
        }
    }

    /// F05: отступ не съедает лимит из шести решёток; диагностика и правка
    /// согласованы.
    #[test]
    fn indented_heading_limit() {
        assert_eq!(
            fix("  #####bad\n   ####bad\n"),
            "  ##### bad\n   #### bad\n"
        );
        // уровни 1–7 и отступы 0–3
        assert_eq!(fix(" #нет"), " # нет");
        assert_eq!(fix("  ##нет"), "  ## нет");
        assert_eq!(fix("   ######нет"), "   ###### нет");
        assert_eq!(fix("    #нет"), "    #нет", "отступ 4 — код, не заголовок");
        assert_eq!(
            fix("  #######нет"),
            "  #######нет",
            "семь решёток с отступом — не заголовок"
        );
        let is = issues("  #####bad\n   ####bad\n");
        assert_eq!(
            is.iter().map(|i| (i.line, i.warn)).collect::<Vec<_>>(),
            vec![(1, false), (2, false)]
        );
    }
}
