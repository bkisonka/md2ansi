//! Инлайновый разбор (md-editor.js:204–503): сканер слева направо с узлами
//! text/html/delimiter и стеком акцентов на фикс-точке.
//!
//! Алгоритм акцентов — по CommonMark: серии разделителей с правилами
//! фланкинга (открытия/закрытия), стек пар, правило «сумма длин кратна трём».
//! Приоритеты — как в эталоне, из порядка сканирования слева направо:
//! скобки ссылки не закрываются внутри код-спанов и автоссылок.
//!
//! Сверх порта — формулы `$…$` и `$$…$$` (правила — в `math_span`) и запись
//! LaTeX `\(...\)`, `\[…\]` (`bracket_span`): узел
//! целиком, содержимое дословно. Порядок сканирования задаёт и приоритет:
//! что встретилось раньше, то и поглощает — `` `$x$` `` — код-спан,
//! `` $`x`$ `` — формула.

use std::cell::RefCell;

use crate::blocks::{Mask, MathLine, Refs, Unpaired};
use crate::entities::{decode_entities, decode_entity};
use crate::lint::strip_escape_pairs;
use crate::util::{
    contains_unescaped_bracket, encode_uri, esc, is_js_ws, js_trim, normalize_label, safe_href,
    unescape_string,
};

#[derive(Debug)]
enum Node {
    /// уже экранированный HTML-текст
    Text(String),
    /// готовый фрагмент (<code>, <a>, <br /> …)
    Html(String),
    /// выключная пара `$$…$$` или `\[…\]`, пересекающая строки абзаца:
    /// разметка целиком; абзац рвётся вокруг неё на блоки (`ParaPart`)
    Display(String),
    /// серия разделителей акцентов
    Delim {
        ch: char,
        /// текущий счётчик (остаток серии)
        n: usize,
        can_open: bool,
        can_close: bool,
        oc: bool,
        cc: bool,
        /// исходная длина серии — для правила «кратно 3»
        orig: usize,
    },
}

/// Подменный символ для астральных (вне BMP) соседей разделителя: JS видит
/// их как одиночные суррогаты — ни пунктуация, ни пробел (P/S-классы и \s
/// не содержат суррогатов). U+E000 (private use) этими свойствами обладает.
const SURROGATE_STANDIN: char = '\u{E000}';

/// «Единица» UTF-16 непосредственно перед byte_idx (как её видит JS).
fn js_unit_prev(raw: &str, byte_idx: usize) -> char {
    if byte_idx == 0 {
        return '\n';
    }
    let b = raw.as_bytes();
    let mut k = byte_idx - 1;
    while k > 0 && (b[k] & 0xC0) == 0x80 {
        k -= 1;
    }
    match raw[k..].chars().next() {
        Some(c) if (c as u32) > 0xFFFF => SURROGATE_STANDIN, // нижний суррогат
        Some(c) => c,
        None => '\n',
    }
}

/// «Единица» UTF-16 непосредственно после byte_idx (как её видит JS).
fn js_unit_next(raw: &str, byte_idx: usize) -> char {
    match raw[byte_idx.min(raw.len())..].chars().next() {
        Some(c) if (c as u32) > 0xFFFF => SURROGATE_STANDIN, // верхний суррогат
        Some(c) => c,
        None => '\n',
    }
}

#[inline]
fn is_special(b: u8) -> bool {
    matches!(
        b,
        b'\\' | b'`' | b'<' | b'_' | b'~' | b'[' | b'*' | b'&' | b'\n' | b'$'
    )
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

/// Инлайн-разбор; `lint` — куда отчётывать непарные открывающие `$`
/// (линтеру; `None` — отчёт не нужен).
pub fn render_inline_tracked(raw: &str, refs: &Refs, lint: Option<DollarLint<'_>>) -> String {
    render_inline_depth(raw, refs, 0, lint)
}

/// Часть абзаца после инлайн-разбора: текст либо выключная пара, пересекшая
/// строки, — с ней абзац рвётся на блоки.
pub enum ParaPart {
    Text(String),
    /// тело пары — между разделителями, с переносами исходника, без пробелов
    /// по краям
    Display(String),
}

/// Абзац по частям: выключная пара на нескольких строках исходника —
/// отдельная часть, текст до и после неё — свои. Пара в одной строке абзаца
/// остаётся в тексте: рисуется в строке, как инлайн-формула.
///
/// Акценты подбираются внутри каждой текстовой части: `*…*` не может
/// обнять пару — она делит абзац на блоки. Переносы строк вплотную к паре
/// и жёсткий разрыв на её месте — не текст, они снимаются.
pub fn render_para_parts(raw: &str, refs: &Refs, lint: Option<DollarLint<'_>>) -> Vec<ParaPart> {
    let mut parts: Vec<ParaPart> = Vec::new();
    let mut chunk: Vec<Node> = Vec::new();
    let mut after_display = false;
    for n in scan_nodes(raw, refs, 0, lint) {
        if let Node::Display(span) = n {
            push_part(&mut parts, &mut chunk, true, after_display);
            parts.push(ParaPart::Display(
                display_body(&span)
                    .trim_start_matches([' ', '\t'])
                    .trim_end()
                    .to_string(),
            ));
            after_display = true;
        } else {
            chunk.push(n);
        }
    }
    push_part(&mut parts, &mut chunk, false, after_display);
    parts
}

/// Текст между парами — готовая часть, если после правки краёв в нём
/// осталось что-то кроме пробелов.
fn push_part(
    parts: &mut Vec<ParaPart>,
    chunk: &mut Vec<Node>,
    before_display: bool,
    after_display: bool,
) {
    resolve_delims(chunk);
    let mut s: String = chunk.drain(..).map(node_html).collect();
    if after_display {
        s = s
            .strip_prefix("<br />")
            .unwrap_or(&s)
            .trim_start()
            .to_string();
    }
    if before_display {
        s = s
            .trim_end()
            .strip_suffix("<br />")
            .unwrap_or(&s)
            .trim_end()
            .to_string();
    }
    if !s.is_empty() {
        parts.push(ParaPart::Text(s));
    }
}

fn node_html(n: Node) -> String {
    match n {
        Node::Text(s) | Node::Html(s) => s,
        Node::Display(span) => math_html(&span),
        Node::Delim { ch, n, .. } => esc(&ch.to_string().repeat(n)),
    }
}

/// Канал связи инлайн-разбора с линтером: куда попал непарный открывающий `$`.
/// Строка считается по переводам текста блока и через `origin` контейнера
/// становится строкой документа.
#[derive(Clone, Copy)]
pub struct DollarLint<'a> {
    /// текст блока верхнего уровня — переводы в нём делят блок на строки
    raw: &'a str,
    /// начало сканируемого текста внутри `raw` (текст ссылки, alt картинки)
    base: usize,
    /// строки блока → строки документа
    origin: &'a [i64],
    /// маска линтера; `None` — разбор только записывает выключные пары
    mask: Option<&'a RefCell<Mask>>,
    /// (начало, конец) каждой выключной пары в байтах `raw` — им блочный
    /// разбор спрашивает, закрывает ли строка `$$` открытую пару абзаца
    display: Option<&'a RefCell<Vec<(usize, usize)>>>,
}

impl<'a> DollarLint<'a> {
    /// Канал для текста блока `raw`, строки которого идут в документе как `origin`.
    pub fn new(raw: &'a str, origin: &'a [i64], mask: &'a RefCell<Mask>) -> Self {
        Self {
            raw,
            base: 0,
            origin,
            mask: Some(mask),
            display: None,
        }
    }

    /// Разбор без маски: только границы выключных пар в тексте `raw`.
    fn display_only(raw: &'a str, display: &'a RefCell<Vec<(usize, usize)>>) -> Self {
        Self {
            raw,
            base: 0,
            origin: &[],
            mask: None,
            display: Some(display),
        }
    }

    /// Тот же канал для сканируемого текста, лежащего в `raw` с позиции `base`.
    fn at(&self, base: usize) -> Self {
        Self { base, ..*self }
    }

    /// Строка документа для позиции `at` сканируемого текста: None, если
    /// текст выходит за границы блока.
    fn doc_line(&self, at: usize) -> Option<usize> {
        let line = self.raw[..self.base + at].matches('\n').count();
        self.origin
            .get(line)
            .copied()
            .filter(|&o| o >= 0)
            .map(|o| o as usize)
    }

    /// Непарный открывающий `$` в позиции `at`, не закрывшийся по причине
    /// `reason`; `price` — сразу за ним цифра (похоже на цену, а не на
    /// формулу: линтер такие не считает ошибкой).
    fn unclosed(&self, at: usize, reason: Unpaired, price: bool) {
        let Some(mask) = self.mask else {
            return;
        };
        if let Some(line) = self.doc_line(at) {
            mask.borrow_mut()
                .unclosed_dollar
                .push((line, reason, price));
        }
    }

    /// Распознанная формула `span` с позиции `at`: линтер и автофикс не
    /// заглядывают внутрь — кавычки формулы не считаются, хвостовые пробелы
    /// на стыке строк не правятся. Запись — на каждую строку формулы.
    fn closed(&self, span: &str, at: usize) {
        if let Some(display) = self.display {
            if is_display(span) {
                display.borrow_mut().push((at, at + span.len()));
            }
        }
        self.record(span, at, false);
    }

    /// Код-спан `span`: запись та же, что у формулы, но в свой список —
    /// кавычки спана законны, и линтер их не считает. Однострочные тоже
    /// записываются: их кавычки (в том числе одиночная внутри парных серий)
    /// не должны добираться автофиксом, а содержимое — проверяться линтером.
    fn closed_code(&self, span: &str, at: usize) {
        self.record(span, at, true);
    }

    /// Строки дословной зоны `span` с позиции `at` — в маску: сколько кавычек
    /// занято на каждой строке, кончается ли на ней строка и какой фрагмент
    /// строки занят (по нему линтер и автофикс получают диапазон байтов).
    fn record(&self, span: &str, at: usize, code: bool) {
        let Some(mask) = self.mask else {
            return;
        };
        let mut mask = mask.borrow_mut();
        let lines = span.matches('\n').count() + 1;
        let mut off = at;
        for (k, piece) in span.split('\n').enumerate() {
            if let Some(line) = self.doc_line(off) {
                let entry = MathLine {
                    line,
                    ticks: piece.matches('`').count(),
                    ticks_plain: strip_escape_pairs(piece).matches('`').count(),
                    open_end: k + 1 < lines,
                    text: piece.to_string(),
                };
                if code {
                    mask.inline_code.push(entry);
                } else {
                    mask.inline_math.push(entry);
                }
            }
            off += piece.len() + 1;
        }
    }
}

/// Выключная пара целиком: `$$…$$` или `\[…\]`.
fn is_display(span: &str) -> bool {
    let b = span.as_bytes();
    b.len() >= 4
        && ((b[0] == b'$' && b[1] == b'$' && b[b.len() - 2] == b'$' && b[b.len() - 1] == b'$')
            || (span.starts_with("\\[") && span.ends_with("\\]")))
}

/// Тело выключной пары — между разделителями (обе пары разделителей — по
/// два байта).
fn display_body(span: &str) -> &str {
    &span[2..span.len() - 2]
}

/// Закрыта ли выключная пара в тексте `raw`: последняя выключная зона
/// заканчивается ровно в конце текста. Блочный сканер спрашивает её,
/// решая, рвать ли абзац прерывателем внутри пары `$$…`
pub fn display_pair_closed(raw: &str, refs: &Refs) -> bool {
    let mut raw = raw.to_string();
    trim_trailing_sp(&mut raw);
    let spans = RefCell::new(Vec::new());
    scan_nodes(&raw, refs, 0, Some(DollarLint::display_only(&raw, &spans)));
    let closed = spans
        .borrow()
        .last()
        .is_some_and(|&(_, end)| end == raw.len());
    closed
}

/// Закрывает ли одинокая строка `closer` (`$$`) выключную пару, открытую
/// в абзаце `para`. Решает тот же инлайн-разбор, что и саму формулу: текст
/// «абзац, перенос, строка» должен закончиться закрытой парой. Открыватель
/// при этом всегда в `para`: за строкой `closer` текста нет, и пара,
/// начавшаяся на ней, закрыться не успела бы.
pub fn closes_display(para: &str, closer: &str, refs: &Refs) -> bool {
    let mut raw = format!("{para}\n{closer}");
    trim_trailing_sp(&mut raw);
    let spans = RefCell::new(Vec::new());
    scan_nodes(&raw, refs, 0, Some(DollarLint::display_only(&raw, &spans)));
    let closed = spans
        .borrow()
        .last()
        .is_some_and(|&(_, end)| end == raw.len());
    closed
}

fn render_inline_depth(
    raw: &str,
    refs: &Refs,
    depth: usize,
    lint: Option<DollarLint<'_>>,
) -> String {
    let mut nodes = scan_nodes(raw, refs, depth, lint);
    resolve_delims(&mut nodes);
    nodes.into_iter().map(node_html).collect()
}

/// Узел формулы: разметка целиком, с разделителями; в HTML — код с языком
/// math (та же роль, что у забора ```math), без обработки содержимого.
/// Выключная пара, пересёкшая строки абзаца, — особый узел `Display`.
fn math_node(span: &str, depth: usize) -> Node {
    if depth == 0 && span.contains('\n') && is_display(span) {
        Node::Display(span.to_string())
    } else {
        Node::Html(math_html(span))
    }
}

/// Сканирование текста в узлы — без подбора акцентов (`resolve_delims`):
/// абзац с выключной парой подбирает их по частям.
fn scan_nodes(raw: &str, refs: &Refs, depth: usize, lint: Option<DollarLint<'_>>) -> Vec<Node> {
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
        // формула в записи LaTeX: \(…\) и \[…\] — та же роль, что $…$ и $$…$$
        if c == b'\\' && matches!(b.get(i + 1), Some(b'(' | b'[')) {
            if let Some(end) = bracket_span(b, i) {
                flush_text(&mut nodes, &mut text);
                nodes.push(math_node(&raw[i..end], depth));
                if let Some(lint) = lint {
                    lint.closed(&raw[i..end], i);
                }
                i = end;
                continue;
            }
        }
        // экранирование: обратный слэш + ASCII-пунктуация → literal
        if c == b'\\' && i + 1 < b.len() && b[i + 1].is_ascii_punctuation() {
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
        // код-спан: серия из N кавычек закрывается ровно N
        if c == b'`' {
            let mut n = 0;
            while b.get(i + n) == Some(&b'`') {
                n += 1;
            }
            let found = code_span_close(raw, i + n, n);
            if found >= 0 {
                let found = found as usize;
                // кавычки спана, пересекающего строки, — содержимое кода: линтер
                // не должен считать их незакрытыми, а автофикс — добирать пару
                if let Some(lint) = lint {
                    lint.closed_code(&raw[i..found + n], i);
                }
                let mut content = raw[i + n..found].replace('\n', " ");
                // правило одного пробела по краям
                let chars = content.chars().count();
                if chars > 2
                    && content.starts_with(' ')
                    && content.ends_with(' ')
                    && !js_trim(&content).is_empty()
                {
                    content = content[1..content.len() - 1].to_string();
                }
                flush_text(&mut nodes, &mut text);
                nodes.push(Node::Html(format!("<code>{}</code>", esc(&content))));
                i = found + n;
                continue;
            }
            text.push_str(&esc(&raw[i..i + n]));
            i += n;
            continue;
        }
        // автоссылки <https://…> и <mail@…>; остальная '<' — literal
        if c == b'<' {
            let rest = &raw[i..];
            let is_url = autolink_url(rest).is_some();
            let m = if is_url {
                autolink_url(rest)
            } else {
                autolink_mail(rest)
            };
            if let Some((addr, len)) = m {
                let href = if is_url {
                    encode_uri(&addr)
                } else {
                    encode_uri(&format!("mailto:{addr}"))
                };
                if safe_href(&href) {
                    flush_text(&mut nodes, &mut text);
                    nodes.push(Node::Html(format!(
                        "<a href=\"{}\">{}</a>",
                        esc(&href),
                        esc(&addr)
                    )));
                    i += len;
                    continue;
                }
            }
            text.push_str("&lt;");
            i += 1;
            continue;
        }
        // ссылка или картинка; «!» с нечётным числом обратных слэшей перед ним
        // картинкой не считается
        if c == b'[' {
            let mut bangs = 0;
            let mut k = i.saturating_sub(2);
            while b.get(k) == Some(&b'\\') {
                bangs += 1;
                if k == 0 {
                    break;
                }
                k -= 1;
            }
            let is_img = i > 0 && b[i - 1] == b'!' && bangs % 2 == 0;
            let li = if depth < 30 {
                parse_link_at(raw, i, refs, depth, is_img, lint)
            } else {
                None
            };
            if let Some(li) = li {
                if is_img && text.ends_with('!') {
                    text.pop();
                }
                flush_text(&mut nodes, &mut text);
                nodes.push(Node::Html(li.html));
                i = li.end;
                continue;
            }
            text.push('[');
            i += 1;
            continue;
        }
        // формула: $…$ или $$…$$ — один узел, содержимое дословно
        if c == b'$' {
            let mut n = 0usize;
            while b.get(i + n) == Some(&b'$') {
                n += 1;
            }
            match math_span(raw, i, n) {
                Span::Closed(end) => {
                    flush_text(&mut nodes, &mut text);
                    nodes.push(math_node(&raw[i..end], depth));
                    if let Some(lint) = lint {
                        lint.closed(&raw[i..end], i);
                    }
                    i = end;
                }
                Span::Refused(reason) => {
                    if let Some(lint) = lint {
                        lint.unclosed(i, reason, b.get(i + n).is_some_and(|d| d.is_ascii_digit()));
                    }
                    text.push_str(&esc(&raw[i..i + n]));
                    i += n;
                }
                Span::Text(end) => {
                    text.push_str(&esc(&raw[i..end]));
                    i = end;
                }
            }
            continue;
        }
        // серии разделителей акцентов
        if matches!(c, b'*' | b'_' | b'~') {
            let mut n = 0;
            while b.get(i + n) == Some(&c) {
                n += 1;
            }
            let run_ch = c as char;
            if (run_ch == '~' && n > 2) || delims >= 5000 {
                text.push_str(&esc(&raw[i..i + n]));
                i += n;
                continue;
            }
            let prev = js_unit_prev(raw, i);
            let next = js_unit_next(raw, i + n);
            let prev_punct = crate::unipunct::is_uni_punct(prev);
            let next_punct = crate::unipunct::is_uni_punct(next);
            let prev_ws = is_js_ws(prev);
            let next_ws = is_js_ws(next);
            let left_f = !next_ws && (!next_punct || prev_ws || prev_punct);
            let right_f = !prev_ws && (!prev_punct || next_ws || next_punct);
            let mut can_open = left_f;
            let mut can_close = right_f;
            if run_ch == '_' {
                // подчёркивание не бывает внутрисловным
                can_open = left_f && (!right_f || prev_punct);
                can_close = right_f && (!left_f || next_punct);
            }
            delims += 1;
            flush_text(&mut nodes, &mut text);
            nodes.push(Node::Delim {
                ch: run_ch,
                n,
                can_open,
                can_close,
                oc: can_open,
                cc: can_close,
                orig: n,
            });
            i += n;
            continue;
        }
        text.push_str(&esc(&raw[i..i + 1]));
        i += 1;
    }
    flush_text(&mut nodes, &mut text);
    nodes
}

/// resolveDelims (md-editor.js:324–364): фикс-точка — после успешной пары
/// скан начинается заново, стек пересобирается. В решении use и в вычитании
/// остатков участвуют ТЕКУЩИЕ счётчики (n), в правиле «кратно 3» — исходные (orig).
fn resolve_delims(nodes: &mut Vec<Node>) {
    let mut changed = true;
    while changed {
        changed = false;
        let mut stack: Vec<usize> = Vec::new();
        let mut idx = 0usize;
        while idx < nodes.len() {
            let (n_can_open, n_can_close, n_ch, n_n, n_orig, n_oc) = match &nodes[idx] {
                Node::Delim {
                    can_open,
                    can_close,
                    ch,
                    n,
                    orig,
                    oc,
                    ..
                } => (*can_open, *can_close, *ch, *n, *orig, *oc),
                _ => {
                    idx += 1;
                    continue;
                }
            };
            if n_can_open {
                stack.push(idx);
            }
            if !n_can_close || stack.is_empty() {
                idx += 1;
                continue;
            }
            // ищем открывателя с вершины стека
            let mut oi: Option<usize> = None;
            for s in (0..stack.len()).rev() {
                let cand = stack[s];
                if cand == idx {
                    continue; // разделитель не парится сам с собой
                }
                if let Node::Delim {
                    ch: o_ch,
                    n: o_n,
                    orig: o_orig,
                    cc: o_cc,
                    ..
                } = &nodes[cand]
                {
                    if *o_ch != n_ch {
                        continue;
                    }
                    // зачёркивание парится только сериями одинаковой длины
                    // 1 или 2: «~a~~» и «~~a~» остаются текстом. Правила
                    // `*` и `_` это не задевает
                    if n_ch == '~' && (*o_n != n_n || n_n > 2) {
                        continue;
                    }
                    // правило «кратно 3» действует, только если один из
                    // разделителей по фланкингу может быть и открывающим,
                    // и закрывающим
                    if n_ch != '~'
                        && (*o_cc || n_oc)
                        && (*o_orig + n_orig) % 3 == 0
                        && !(*o_orig % 3 == 0 && n_orig % 3 == 0)
                    {
                        continue;
                    }
                    oi = Some(cand);
                    break;
                }
            }
            let Some(oi) = oi else {
                // закрыватель без пары больше не пытается
                if let Node::Delim { can_close, .. } = &mut nodes[idx] {
                    *can_close = false;
                }
                idx += 1;
                continue;
            };
            let o_n = match &nodes[oi] {
                Node::Delim { n, .. } => *n,
                _ => unreachable!(),
            };
            // разделители между парой снимаются со стека и остаются literal-ом
            for node in &mut nodes[oi + 1..idx] {
                if let Node::Delim { ch, n, .. } = node {
                    let s = esc(&ch.to_string().repeat(*n));
                    *node = Node::Text(s);
                }
            }
            let use_n = if n_ch == '~' {
                o_n.min(n_n)
            } else if o_n >= 2 && n_n >= 2 {
                2
            } else {
                1
            };
            let tag = if n_ch == '~' {
                "del"
            } else if use_n == 2 {
                "strong"
            } else {
                "em"
            };
            // вставка закрывателя перед n и открывателя после o
            nodes.insert(idx, Node::Html(format!("</{tag}>")));
            nodes.insert(oi + 1, Node::Html(format!("<{tag}>")));
            // n теперь на idx+2 (вставки до него), o — на oi
            let mut n_pos = idx + 2;
            let (o_left, n_left) = (o_n - use_n, n_n - use_n);
            let o_removed = o_left == 0;
            let n_removed = n_left == 0;
            // сначала значения, затем удаления (индексы смещаются)
            if let Node::Delim { n, .. } = &mut nodes[oi] {
                *n = o_left;
            }
            if o_removed {
                nodes.remove(oi);
                n_pos -= 1;
            }
            if n_removed {
                nodes.remove(n_pos);
            } else if let Node::Delim { n, .. } = &mut nodes[n_pos] {
                *n = n_left;
            }
            changed = true;
            break; // пересобираем стек после изменения узлов
        }
    }
}

/* ===== Формулы ===== */

/// Открывающий `$` может начать формулу, только если за ним стоит непробельный
/// символ (конец текста — тоже «пробел», как во flanking-правилах спеки);
/// серия из 3+ долларов — литерал. Выключной паре `$$` пробел после
/// открывающей разрешён — как `\[…\]`.
fn dollar_opener(b: &[u8], i: usize, n: usize) -> bool {
    match n {
        // конец текста — тоже «пробел»: содержимого нет, формулы нет
        2 => b.get(i + 2).is_some(),
        1 => matches!(b.get(i + 1), Some(c) if !c.is_ascii_whitespace()),
        _ => false,
    }
}

/// Формула с открывающей серией из n (1 или 2) долларов в позиции i: конец
/// узла — сразу за закрывающей серией, либо причина отказа. Правила (как в
/// `mathWith` Pandoc): содержимое непустое; закрывающий `$` — первая же
/// встреченная серия не короче открывающей и не перед цифрой (иначе «US$5 и
/// CA$10» было бы формулой). Инлайну `$…$` нужно ещё, чтобы открывающий и
/// закрывающий стояли вплотную к содержимому; выключной паре `$$…$$` пробелы
/// вокруг содержимого разрешены — цен из пар долларов не бывает. Серия,
/// которой не хватает длины, — содержимое: одиночный `$` внутри `$$…$$`.
/// `\X` пропускается парами, так что `\$` — не разделитель, а пробел в паре —
/// не пробел перед закрывающим (`$\ $` — формула).
///
/// Отказ не запоминается: каждый поиск доходит лишь до ближайшей серии `$`,
/// а следующий открывающий стоит в ней или позже — прогоны не перекрываются,
/// и разбор линеен.
enum Span {
    /// Формула: конец узла — сразу за закрывающей серией.
    Closed(usize),
    /// Открывающая без закрывающей; причина — для линтера.
    Refused(Unpaired),
    /// Не формула: текст до `end`. Открывающей не было (серия в конце текста
    /// или из 3+ долларов) — либо пара `$$` оказалась из одних пробелов
    /// (`$$ $$`): тогда обе её серии и пробелы между ними.
    Text(usize),
}

fn math_span(raw: &str, i: usize, n: usize) -> Span {
    let b = raw.as_bytes();
    if !dollar_opener(b, i, n) {
        return Span::Text(i + n);
    }
    let from = i + n;
    let mut j = from;
    // предыдущий байт — второй в паре `\X`
    let mut after_pair = false;
    // встречался ли непробельный знак содержимого — нужно только паре `$$`,
    // которой пробелы вокруг содержимого разрешены
    let mut solid = n == 1;
    while j < b.len() {
        if b[j] == b'\\' && j + 1 < b.len() {
            j += 2;
            after_pair = true;
            solid = true;
            continue;
        }
        if b[j] == b'$' {
            let mut m = 0;
            while b.get(j + m) == Some(&b'$') {
                m += 1;
            }
            if m < n {
                j += m;
                after_pair = false;
                solid = true;
                continue;
            }
            // пустая пара `$$ $$` — не формула и не оборванная: как `\[ \]`
            if n == 2 && !solid && j > from {
                return Span::Text(j + n);
            }
            let after_space = !after_pair && matches!(b[j - 1], b' ' | b'\t' | b'\n');
            // инлайну `$…$` пробел перед закрывающим запрещён, паре `$$` — нет
            let spaced = j > from && !after_space || (n == 2 && solid);
            if spaced && !b.get(j + n).is_some_and(|d| d.is_ascii_digit()) {
                return Span::Closed(j + n);
            }
            return Span::Refused(if spaced {
                Unpaired::DigitAfter
            } else {
                Unpaired::SpaceBefore
            });
        }
        solid |= !b[j].is_ascii_whitespace();
        j += 1;
        after_pair = false;
    }
    Span::Refused(Unpaired::NoCloser)
}

/// Формула в записи LaTeX: `\(`…`\)` в позиции i — инлайн, `\[`…`\]` —
/// выключная. Иначе, чем у долларов:
///
/// * `\(` — вплотную к содержимому: `\(x\)` — формула, `\( x\)` —
///   экранированные скобки в тексте; инлайн пишется в плотном тексте;
/// * `\[` — с пробелами внутри: `\[ x \]` — формула;
/// * содержимое непустое;
/// * за закрывающей `\]` не стоит `(` или `\(` — так пишут литеральные
///   скобки вокруг ссылки (`\[текст\](адрес)`, `\[текст\]\(адрес\)`), а не
///   формулу;
/// * сразу за открывающей парой `\\` — экранированный слеш, не формула
///   (спека, пример 12: `\[\\\]` — литеральные `[\]`).
///
/// Закрывающий разделитель — первый встреченный, `\X` пропускается парами.
/// Поиск останавливается на первой же скобке с обратным слешем — не та,
/// значит формула не закрыта; следующий открывающий стоит в ней или позже,
/// прогоны не перекрываются, и разбор линеен. Незакрытая `\(` — просто
/// экранированная скобка: линтер молчит, иначе ругался бы на `\[не ссылка](/адрес)`.
/// Первый неэкранированный `]` в строке (для метки полной ссылки): пары
/// `\X` пропускаются целиком. None — метка синтаксически не закрыта
fn label_close(s: &str) -> Option<usize> {
    let b = s.as_bytes();
    let mut j = 0;
    while j < b.len() {
        if b[j] == b'\\' {
            j += 2;
            continue;
        }
        if b[j] == b']' {
            return Some(j);
        }
        j += 1;
    }
    None
}

fn bracket_span(b: &[u8], i: usize) -> Option<usize> {
    let close = match b.get(i + 1)? {
        b'(' => {
            if matches!(b.get(i + 2), None | Some(b' ' | b'\t' | b'\n')) {
                return None;
            }
            b')'
        }
        b'[' => b']',
        _ => return None,
    };
    if b.get(i + 2) == Some(&b'\\') && b.get(i + 3) == Some(&b'\\') {
        return None;
    }
    // `\]\(` — литеральные скобки вокруг ссылки (`\[текст\]\(адрес\)`): пара
    // `\[…\]` перед `\(` уже не формула, и следующая за ней `\(` — тоже
    if close == b')' && i >= 2 && &b[i - 2..i] == b"\\]" {
        return None;
    }
    let mut j = i + 2;
    while j + 1 < b.len() {
        if b[j] != b'\\' {
            j += 1;
            continue;
        }
        match b[j + 1] {
            c if c == close => {
                // пусто или одни пробелы — не формула; для `\]` — ещё и ссылка следом
                let link = close == b']'
                    && matches!(
                        (b.get(j + 2), b.get(j + 3)),
                        (Some(b'('), _) | (Some(b'\\'), Some(b'('))
                    );
                let blank = b[i + 2..j].iter().all(u8::is_ascii_whitespace);
                return (!blank && !link).then_some(j + 2);
            }
            // другая скобка с слешем — не закрылась
            b'(' | b'[' | b')' | b']' => return None,
            // прочие `\X` — пара
            _ => j += 2,
        }
    }
    None
}

/// Мягкий перенос строки внутри формулы — пробел, как у текста абзаца:
/// пробелы по краям строки убираются. Иное содержимое не трогается.
/// Только для ПОКАЗА исходника: лексер рисования обязан видеть физические
/// границы строк ДО удаления комментария — иначе «$a%q\n+b$» терял «+b»
pub(crate) fn softbreaks_to_spaces(s: &str) -> String {
    if !s.contains('\n') {
        return s.to_string();
    }
    let mut out = String::with_capacity(s.len());
    let mut after_break = false;
    for ch in s.chars() {
        match ch {
            '\n' => {
                while out.ends_with([' ', '\t']) {
                    out.pop();
                }
                out.push(' ');
                after_break = true;
            }
            ' ' | '\t' if after_break => {}
            _ => {
                after_break = false;
                out.push(ch);
            }
        }
    }
    out
}

/// Узел формулы: разметка целиком, с разделителями; в HTML — код с языком
/// math (та же роль, что у забора ```math), без обработки содержимого.
fn math_html(span: &str) -> String {
    // перенос строки сохраняется: комментарий «%» в лексере рисования ест
    // до конца ФИЗИЧЕСКОЙ строки; пробелом его заменит показ исходника
    format!("<code class=\"language-math\">{}</code>", esc(span))
}

/* ===== Код-спаны и автоссылки ===== */

/// Находит закрывающую серию из ровно n кавычек; -1, если её нет.
fn code_span_close(raw: &str, from: usize, n: usize) -> isize {
    let b = raw.as_bytes();
    let mut j = from;
    while j < b.len() {
        if b[j] != b'`' {
            j += 1;
            continue;
        }
        let mut m = 0;
        while b.get(j + m) == Some(&b'`') {
            m += 1;
        }
        if m == n {
            return j as isize;
        }
        j += m;
    }
    -1
}

/// /^<([a-zA-Z][a-zA-Z0-9+.-]{1,31}:[^ \t\n<>]*)>/ → (адрес, длина совпадения)
fn autolink_url(s: &str) -> Option<(String, usize)> {
    let b = s.as_bytes();
    if b.first() != Some(&b'<') || !b.get(1).is_some_and(|c| c.is_ascii_alphabetic()) {
        return None;
    }
    // r = индекс первого символа вне класса после первой буквы схемы
    let mut r = 1;
    while r < b.len() && (b[r].is_ascii_alphanumeric() || matches!(b[r], b'+' | b'.' | b'-')) {
        r += 1;
    }
    // длина схемы = r − 1 (символы 1..r), по спеке 2..=32; ':' — сразу за ней
    // (':' вне класса — жадный подбор упирается ровно в неё)
    if !(2..=32).contains(&(r - 1)) || b.get(r) != Some(&b':') {
        return None;
    }
    let mut q = r + 1;
    while q < b.len() && !matches!(b[q], b' ' | b'\t' | b'\n' | b'<' | b'>') {
        q += 1;
    }
    if b.get(q) != Some(&b'>') {
        return None;
    }
    Some((s[1..q].to_string(), q + 1))
}

/// /^<([a-zA-Z0-9._+~-]+@метка(\.метка)+)>/ → (адрес, длина совпадения)
fn autolink_mail(s: &str) -> Option<(String, usize)> {
    let b = s.as_bytes();
    if b.first() != Some(&b'<') {
        return None;
    }
    let mut i = 1;
    while i < b.len()
        && (b[i].is_ascii_alphanumeric() || matches!(b[i], b'.' | b'_' | b'+' | b'~' | b'-'))
    {
        i += 1;
    }
    if i == 1 || b.get(i) != Some(&b'@') {
        return None;
    }
    i += 1;
    // метка: [alnum]([alnum-]{0,61}[alnum])? — 1..=63, края алфавитно-цифровые;
    // первая метка идёт сразу после @, далее одна или несколько «.метка»
    let parse_label = |i: usize| -> Option<usize> {
        if !b.get(i).is_some_and(|c| c.is_ascii_alphanumeric()) {
            return None;
        }
        let start = i;
        let mut j = i;
        while j < b.len() && (b[j].is_ascii_alphanumeric() || b[j] == b'-') {
            j += 1;
        }
        let mut len = j - start;
        if len > 63 {
            len = 63;
        }
        while len >= 2 && !b[start + len - 1].is_ascii_alphanumeric() {
            len -= 1;
        }
        Some(start + len)
    };
    i = parse_label(i)?;
    let mut labels = 1usize;
    loop {
        if b.get(i) != Some(&b'.') {
            break;
        }
        match parse_label(i + 1) {
            Some(next) => {
                i = next;
                labels += 1;
            }
            None => break,
        }
    }
    if labels == 0 || b.get(i) != Some(&b'>') {
        return None;
    }
    Some((s[1..i].to_string(), i + 1))
}

/* ===== Ссылки и картинки (md-editor.js:365–484) ===== */

struct LinkParsed {
    html: String,
    end: usize,
}

/// parseLinkAt: i указывает на '['. Ссылка не может содержать другую ссылку —
/// внутренняя имеет приоритет.
fn parse_link_at(
    raw: &str,
    i: usize,
    refs: &Refs,
    depth: usize,
    is_img: bool,
    lint: Option<DollarLint<'_>>,
) -> Option<LinkParsed> {
    let b = raw.as_bytes();
    let pos = i + 1;
    // закрывающая ] с учётом вложенности и экранирования;
    // автоссылки и закрытые код-спаны поглощают символы целиком
    let mut depth_br = 1i64;
    let mut label_end = None;
    let mut j = pos;
    while j < b.len() {
        if b[j] == b'\\' {
            j += 2;
            continue;
        }
        if b[j] == b'<' {
            let am = autolink_url(&raw[j..]).or_else(|| autolink_mail(&raw[j..]));
            if let Some((_, len)) = am {
                j += len;
                continue;
            }
        }
        if b[j] == b'`' {
            let mut rn = 0;
            while b.get(j + rn) == Some(&b'`') {
                rn += 1;
            }
            let ce = code_span_close(raw, j + rn, rn);
            if ce >= 0 {
                j = ce as usize + rn;
                continue;
            }
        }
        // формула — успешно разобранная зона съедается целиком: скобки
        // внутри неё глубину метки ссылки не меняют
        if b[j] == b'$' {
            let mut n = 0;
            while b.get(j + n) == Some(&b'$') {
                n += 1;
            }
            if let Span::Closed(end) = math_span(raw, j, n) {
                j = end;
            } else {
                j += n;
            }
            continue;
        }
        if b[j] == b'[' {
            depth_br += 1;
        } else if b[j] == b']' {
            depth_br -= 1;
            if depth_br == 0 {
                label_end = Some(j);
                break;
            }
        }
        j += 1;
    }
    let label_end = label_end?;
    let label = &raw[pos..label_end];
    let mut k = label_end + 1;
    let dest: Option<String>;
    let mut title: Option<String> = None;
    let end;
    if b.get(k) == Some(&b'(') {
        k += 1;
        // части ссылки могут разрывать строки
        while matches!(b.get(k), Some(b' ' | b'\t' | b'\n')) {
            k += 1;
        }
        // адрес — общий сканер с определениями ссылок: угловая форма без
        // неэкранированных `<`, голая не терпит пробелов даже в скобках
        let (d, next, _angle) = crate::blocks::scan_link_dest(raw, k)?;
        k = next;
        while matches!(b.get(k), Some(b' ' | b'\t' | b'\n')) {
            k += 1;
        }
        if matches!(b.get(k), Some(b'"' | b'\'' | b'(')) {
            // заголовок: скобочная форма допускает сбалансированные внутренние скобки
            let open_ch = b[k];
            let close_ch = if open_ch == b'(' { b')' } else { open_ch };
            let mut t = String::new();
            let mut closed = false;
            let mut bal = 0i64;
            let mut j = k + 1;
            while j < b.len() {
                let ch = b[j];
                if ch == b'\\' && j + 1 < b.len() {
                    t.push('\\');
                    let next = raw[j + 1..].chars().next().unwrap();
                    t.push(next);
                    j += 1 + next.len_utf8();
                    continue;
                }
                if open_ch == b'(' && ch == b'(' {
                    bal += 1;
                    t.push('(');
                    j += 1;
                    continue;
                }
                if ch == close_ch {
                    if bal > 0 {
                        bal -= 1;
                        t.push(close_ch as char);
                        j += 1;
                        continue;
                    }
                    closed = true;
                    break;
                }
                let ch_len = raw[j..].chars().next().map(char::len_utf8).unwrap_or(1);
                t.push_str(&raw[j..j + ch_len]);
                j += ch_len;
            }
            if !closed {
                return None;
            }
            title = Some(t);
            k = j + 1;
            while matches!(b.get(k), Some(b' ' | b'\t' | b'\n')) {
                k += 1;
            }
        }
        if b.get(k) != Some(&b')') {
            // инлайн-адрес не разобрался: по спеке пробуется короткая ссылка по метке
            let def = refs.map.get(&normalize_label(label))?;
            if contains_unescaped_bracket(label) {
                return None;
            }
            dest = Some(def.url.clone());
            title = def.title.clone();
            end = label_end + 1;
        } else {
            dest = Some(d);
            end = k + 1;
        }
    } else if b.get(k) == Some(&b'[') {
        // полная ссылка [текст][id]; метка — с экранированием, как в определениях
        match label_close(&raw[k + 1..]).map(|r| r + k + 1) {
            Some(close) => {
                let id_raw = &raw[k + 1..close];
                // идентификатор метки не содержит неэкранированных скобок; текст — может
                if contains_unescaped_bracket(id_raw) {
                    return None;
                }
                let mut id = normalize_label(id_raw);
                if id.is_empty() {
                    id = normalize_label(label);
                }
                end = close + 1;
                let def = refs.map.get(&id)?;
                dest = Some(def.url.clone());
                title = def.title.clone();
            }
            None => {
                // вторая метка синтаксически не закрыта: короткая форма по
                // метке, не поглощая остаток строки
                if contains_unescaped_bracket(label) {
                    return None;
                }
                let def = refs.map.get(&normalize_label(label))?;
                dest = Some(def.url.clone());
                title = def.title.clone();
                end = label_end + 1;
            }
        }
    } else {
        // короткая форма: метка сама является идентификатором
        if contains_unescaped_bracket(label) {
            return None;
        }
        let def = refs.map.get(&normalize_label(label))?;
        dest = Some(def.url.clone());
        title = def.title.clone();
        end = label_end + 1;
    }
    // пустой адрес <> валиден по CommonMark (ссылка на текущую страницу)
    let dest = dest?;
    if !dest.is_empty() && !safe_href(&dest) {
        return None;
    }
    // адрес: экранирования/entities снимаются, спецсимволы процент-кодируются;
    // заголовок: экранирования/entities снимаются; alt — текстовая проекция метки
    let href = encode_uri(&unescape_string(&dest));
    let t = match &title {
        Some(ti) => format!(" title=\"{}\"", esc(&unescape_string(ti))),
        None => String::new(),
    };
    if is_img {
        // непарные `$` в alt и тексте ссылки считаются от начала метки
        let inner = lint.map(|l| l.at(pos));
        let alt = inline_text(label, refs, depth + 1, inner);
        return Some(LinkParsed {
            html: format!("<img src=\"{}\" alt=\"{}\"{t} />", esc(&href), esc(&alt)),
            end,
        });
    }
    // ссылка не может содержать другую ссылку: внутренняя имеет приоритет
    let inner = lint.map(|l| l.at(pos));
    let label_html = render_inline_depth(label, refs, depth + 1, inner);
    if let Some(p) = label_html.find("<a") {
        let after = label_html[p + 2..].chars().next();
        if after == Some('>') || after.is_some_and(is_js_ws) {
            return None;
        }
    }
    Some(LinkParsed {
        html: format!("<a href=\"{}\"{t}>{label_html}</a>", esc(&href)),
        end,
    })
}

/// inlineText (md-editor.js:487–495): текстовая проекция инлайнов для alt
/// картинок — вложенные картинки дают свой alt, жёсткий перенос — как \n.
fn inline_text(raw: &str, refs: &Refs, depth: usize, lint: Option<DollarLint<'_>>) -> String {
    let html = render_inline_depth(raw, refs, depth, lint);
    // 1) <img …/> → содержимое их alt (расшифрованное)
    let mut with_alt = String::with_capacity(html.len());
    {
        let b = html.as_bytes();
        let mut i = 0;
        while i < b.len() {
            if html[i..].starts_with("<img ") {
                if let Some(gt) = html[i..].find('>') {
                    // атрибуты не содержат '>' (экранирован) — первый '>' и есть
                    // конец; самопорождённый тег всегда заканчивается " />",
                    // то есть '/' стоит непосредственно перед '>'
                    if gt >= 1 && &html[i + gt - 1..i + gt + 1] == "/>" {
                        let attrs = &html[i + 5..i + gt - 1];
                        let alt = match attrs.find("alt=\"") {
                            Some(p) => {
                                let rest = &attrs[p + 5..];
                                match rest.find('"') {
                                    Some(q) => &rest[..q],
                                    None => "",
                                }
                            }
                            None => "",
                        };
                        // вложенный alt остаётся экранированным: расшифровка
                        // одна, в общем конце. Раньше раннее декодирование
                        // превращало &lt;b&gt; в <b>, и снятие тегов его
                        // съедало — часть alt картинки терялась
                        with_alt.push_str(alt);
                        i += gt + 1;
                        continue;
                    }
                }
            }
            let ch_len = html[i..].chars().next().map(char::len_utf8).unwrap_or(1);
            with_alt.push_str(&html[i..i + ch_len]);
            i += ch_len;
        }
    }
    // 2) <br /> → \n; 3) снятие остальных тегов; 4) расшифровка entities
    let with_br = with_alt.replace("<br />", "\n");
    let mut stripped = String::with_capacity(with_br.len());
    {
        let b = with_br.as_bytes();
        let mut i = 0;
        while i < b.len() {
            if b[i] == b'<' {
                match with_br[i..].find('>') {
                    Some(gt) => {
                        i += gt + 1;
                        continue;
                    }
                    None => {
                        stripped.push('<');
                        i += 1;
                        continue;
                    }
                }
            }
            let ch_len = with_br[i..].chars().next().map(char::len_utf8).unwrap_or(1);
            stripped.push_str(&with_br[i..i + ch_len]);
            i += ch_len;
        }
    }
    decode_entities(&stripped)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn r(s: &str) -> String {
        render_inline_tracked(s, &Refs::default(), None)
    }

    fn r_ref(s: &str, refs: &[(&str, &str)]) -> String {
        let mut rr = Refs::default();
        for (k, v) in refs {
            rr.map.insert(
                normalize_label(k),
                crate::blocks::RefDef {
                    url: v.to_string(),
                    title: None,
                },
            );
        }
        render_inline_tracked(s, &rr, None)
    }

    /// Формула — узел с дословной разметкой.
    fn m(inner: &str) -> String {
        format!("<code class=\"language-math\">{inner}</code>")
    }

    /// Инлайн-разбор текста с маской: она — результат.
    fn mask_of(s: &str) -> Mask {
        let mask = RefCell::new(Mask::default());
        let origin: Vec<i64> = (0..=s.matches('\n').count()).map(|k| k as i64).collect();
        let _ = render_inline_tracked(
            s,
            &Refs::default(),
            Some(DollarLint::new(s, &origin, &mask)),
        );
        mask.into_inner()
    }

    /// Непарные открывающие `$`: (строка, причина, сразу за `$` цифра).
    fn unclosed(s: &str) -> Vec<(usize, Unpaired, bool)> {
        mask_of(s).unclosed_dollar
    }

    #[test]
    fn math_spans() {
        assert_eq!(r("$x^2$"), m("$x^2$"));
        assert_eq!(r("$x$ и $y$"), format!("{} и {}", m("$x$"), m("$y$")));
        // содержимое дословно: акценты, экранирования и entities не разбираются
        assert_eq!(
            r("$*a* \\alpha &amp; <b>$"),
            m("$*a* \\alpha &amp;amp; &lt;b&gt;$")
        );
        // формула может начинаться с цифры
        assert_eq!(r("$2 + 2 = 4$"), m("$2 + 2 = 4$"));
        // $$…$$ в тексте — та же формула, дословно с обеими парами
        assert_eq!(r("a $$x^2$$ b"), format!("a {} b", m("$$x^2$$")));
        assert_eq!(
            r("$$x$$$"),
            format!("{}$", m("$$x$$")),
            "остаток серии — литерал"
        );
    }

    #[test]
    fn dollars_without_a_pair_are_literal() {
        // цены — не формулы: закрывающий не после пробела и не перед цифрой
        assert_eq!(r("I have $5 and $10."), "I have $5 and $10.");
        assert_eq!(r("US$5 и CA$10"), "US$5 и CA$10");
        assert_eq!(r("20$ and 30$"), "20$ and 30$");
        // открывающий — не перед пробельным символом (конец текста в их числе)
        assert_eq!(r("$ x$"), "$ x$");
        assert_eq!(r("$$"), "$$");
        assert_eq!(
            r("цена: $$5"),
            "цена: $$5",
            "пара без закрывающей — литерал"
        );
        // закрывающий — не после пробельного и не перед цифрой
        assert_eq!(r("$x $"), "$x $");
        assert_eq!(r("$x\n$"), "$x\n$", "перенос строки перед закрывающим");
        assert_eq!(r("$x$2"), "$x$2");
        // серия из 3+ долларов — литерал
        assert_eq!(r("$$$x$$$"), "$$$x$$$");
    }

    /// Примеры официального spec-набора, где встречается `$` (№12, 354, 650):
    /// всюду одиночный доллар — расширение их не затрагивает.
    #[test]
    fn spec_dollars_stay_literal() {
        assert_eq!(r("*$*alpha."), "*$*alpha.");
        assert_eq!(r("hello $.;'there"), "hello $.;'there");
        assert_eq!(r("\\$"), "$");
        assert_eq!(r("\\$\\%"), "$%");
    }

    #[test]
    fn math_and_escapes() {
        // `\$` внутри формулы — не разделитель
        assert_eq!(r("$a \\$ b$"), m("$a \\$ b$"));
        assert_eq!(
            r("$a \\$ b"),
            "$a $ b",
            "и не закрывает оборванную: вне формулы `\\$` — обычное экранирование"
        );
        // экранированный доллар не открывает; `\\` — литерал, за ним формула
        assert_eq!(r("\\$x$"), "$x$");
        assert_eq!(r("\\\\$x$"), format!("\\{}", m("$x$")));
    }

    #[test]
    fn math_precedence() {
        // что встретилось раньше при сканировании, то и поглощает
        assert_eq!(r("`$x$`"), "<code>$x$</code>", "код-спан раньше");
        assert_eq!(r("$`x`$"), m("$`x`$"), "формула раньше");
        assert_eq!(r("*$x$*"), format!("<em>{}</em>", m("$x$")));
        assert_eq!(r("$*a*$"), m("$*a*$"), "акценты внутри формулы — дословно");
        assert_eq!(
            r("[ссылка $x^2$](/url)"),
            format!("<a href=\"/url\">ссылка {}</a>", m("$x^2$"))
        );
    }

    #[test]
    fn softbreak_inside_math_is_a_space() {
        // физический перенос сохраняется в исходнике формулы ДО рисования:
        // лексер удаляет «%»-комментарий только до конца СВОЕЙ строки
        // ($a%q\n+b$ — «a + b», а не «a»). Пробелом перенос заменяют
        // потребители показа (--math=source), не парсер
        assert_eq!(r("$a +\nb$"), m("$a +\nb$"));
        assert_eq!(
            r("$a +  \nb$"),
            m("$a +  \nb$"),
            "хвостовые пробелы строки формулы — её содержимое"
        );
        assert_eq!(
            r("$a  +  \n\t b$"),
            m("$a  +  \n\t b$"),
            "внутри строки пробелы сохраняются дословно"
        );
    }

    #[test]
    fn unclosed_dollars_are_reported() {
        use Unpaired::{NoCloser, SpaceBefore};
        assert_eq!(unclosed("$x$"), vec![]);
        assert_eq!(unclosed("a $x b"), vec![(0, NoCloser, false)]);
        // `$200` видит `$` после пробела, но без пары он — тоже открывающий:
        // каждый открывающий — своя запись
        assert_eq!(
            unclosed("$100 и $200"),
            vec![(0, SpaceBefore, true), (0, NoCloser, true)]
        );
        // строка открывающего, не первая строка абзаца
        assert_eq!(
            unclosed("a\nb $x\nc $5 $y"),
            vec![
                (1, SpaceBefore, false),
                (2, SpaceBefore, true),
                (2, NoCloser, false)
            ]
        );
        // в тексте ссылки, в alt картинки и в несостоявшейся ссылке
        assert_eq!(unclosed("[a $x](/u)"), vec![(0, NoCloser, false)]);
        assert_eq!(unclosed("![a\nb $x](/i.png)"), vec![(1, NoCloser, false)]);
        assert_eq!(unclosed("[a $x](javascript:q)"), vec![(0, NoCloser, false)]);
        // конец текста — не открывающий
        assert_eq!(unclosed("$$"), vec![]);
    }

    #[test]
    fn later_opener_is_searched_after_a_failed_one() {
        // `$$a` без пары не отменяет поиск для позднейшей `$b$`: отказ
        // запоминается отдельно для серий из одного и из двух долларов
        assert_eq!(r("$$a $b$$1"), format!("$$a {}$1", m("$b$")));
        // `$$a` — непарный открывающий (закрывающую `$$` портит цифра),
        // `$1` — второй, сразу за ним цифра
        assert_eq!(
            unclosed("$$a $b$$1"),
            vec![
                (0, Unpaired::DigitAfter, false),
                (0, Unpaired::NoCloser, true)
            ]
        );
    }

    #[test]
    fn first_dollar_run_must_close() {
        // закрывающий — первая же серия `$` после открывающего; не годится —
        // формулы нет. Жадный поиск до первого годящегося склеивал в «формулу»
        // цены, текст между ними и следующую формулу
        assert_eq!(
            r("Цена $5 и $10, а формула $x + y$ здесь."),
            format!("Цена $5 и $10, а формула {} здесь.", m("$x + y$"))
        );
        assert_eq!(
            r("За $5 решаем $x + y$."),
            format!("За $5 решаем {}.", m("$x + y$"))
        );
        assert_eq!(
            r("Формула $x $ здесь.\nФормула $y$ здесь."),
            format!("Формула $x $ здесь.\nФормула {} здесь.", m("$y$"))
        );
        assert_eq!(r("$x $ и $y$"), format!("$x $ и {}", m("$y$")));
        assert_eq!(r("$x$2 и $y$"), format!("$x$2 и {}", m("$y$")));
        // пара `$…$` внутри цепочки цен — формула, как и в Pandoc
        assert_eq!(
            r("Цена $5 и $10, US$5, CA$10, сумма 100$ и 200$."),
            format!("Цена $5 и $10, US$5, CA{} и 200$.", m("$10, сумма 100$"))
        );
        // одиночный `$` внутри $$…$$ — содержимое, а не закрывающая серия
        assert_eq!(r("$$a $ b$ c$$"), m("$$a $ b$ c$$"));
        // а вот цифра после закрывающей пары — отказ; следующая серия
        // открывает новую формулу, как и у одиночных `$`
        assert_eq!(r("$$a $$5 b$$"), format!("$$a {}", m("$$5 b$$")));
    }

    /// Выключной паре `$$…$$` пробелы вокруг содержимого разрешены — как
    /// `\[…\]`; инлайну `$…$` по-прежнему нет.
    #[test]
    fn display_pair_allows_spaces() {
        assert_eq!(r("$$ E = mc^2 $$"), m("$$ E = mc^2 $$"));
        assert_eq!(
            r("до $$ E = mc^2 $$ после"),
            format!("до {} после", m("$$ E = mc^2 $$"))
        );
        assert_eq!(r("$$a $$"), m("$$a $$"));
        // перенос строки внутри сохраняется дословно (см. softbreak выше)
        assert_eq!(r("$$\na\n$$"), m("$$\na\n$$"));
        // одни пробелы внутри — не формула и не оборванная: обе серии — текст,
        // линтер молчит (как у `\[ \]`)
        assert_eq!(r("a $$ $$ b"), "a $$ $$ b");
        assert_eq!(unclosed("a $$ $$ b"), vec![]);
        assert_eq!(unclosed("$$ $$"), vec![]);
        assert_eq!(unclosed("$$ $$5"), vec![]);
        // конец текста — не открывающий; после него идёт текст — открывающий,
        // и без закрывающей пары линтер о нём говорит
        assert_eq!(r("$$"), "$$");
        assert_eq!(r("$$ x"), "$$ x");
        assert_eq!(unclosed("a $$"), vec![]);
        assert_eq!(unclosed("a $$\n b"), vec![(0, Unpaired::NoCloser, false)]);
        // цена в двойных долларах — не формула: закрывающая перед цифрой
        assert_eq!(r("$$5 и $$10"), "$$5 и $$10");
        assert_eq!(unclosed("$$ x"), vec![(0, Unpaired::NoCloser, false)]);
        assert_eq!(unclosed("$$ x $$"), vec![]);
        assert_eq!(
            unclosed("$$ x $$5"),
            vec![
                (0, Unpaired::DigitAfter, false),
                (0, Unpaired::NoCloser, true),
            ]
        );
        // инлайн без пробелов — как раньше
        assert_eq!(r("$ x$ и $x $"), "$ x$ и $x $");
    }

    #[test]
    fn escaped_space_is_not_a_space_before_closer() {
        // `\ ` — команда интервала (control space), а не пробел перед
        // закрывающим: Pandoc такую формулу принимает
        assert_eq!(r(r"$\ $"), m("$\\ $"));
        assert_eq!(
            r(r"Между $a\ $ и $b$"),
            format!("Между {} и {}", m("$a\\ $"), m("$b$"))
        );
        // таб в паре `\X` — то же самое
        assert_eq!(r("$a\\\t$"), m("$a\\\t$"));
        // перевод строки в паре: формула `$a\⏎$` закрывается на следующей
        // строке; перенос сохраняется — его заменит показ исходника
        assert_eq!(r("$a\\\n$"), m("$a\\\n$"));
        assert_eq!(r(r"$a\ $2"), "$a\\ $2", "цифра после закрывающего — отказ");
        // настоящий пробел перед закрывающим — по-прежнему отказ
        assert_eq!(r(r"$a \ $"), m("$a \\ $"), "пробел и до пары тоже допустим");
        assert_eq!(r(r"$a \  $"), "$a \\  $");
    }

    #[test]
    fn unpaired_dollars_know_why() {
        use Unpaired::{DigitAfter, NoCloser, SpaceBefore};
        // формула выглядит закрытой
        assert_eq!(unclosed("$x $"), vec![(0, SpaceBefore, false)]);
        assert_eq!(
            unclosed("$x$2"),
            vec![(0, DigitAfter, false), (0, NoCloser, true)],
            "`$2` — второй открывающий, сразу за ним цифра"
        );
        assert_eq!(
            unclosed("$x $2"),
            vec![(0, SpaceBefore, false), (0, NoCloser, true)]
        );
        // формула есть: цена перед ней не считается
        assert_eq!(
            unclosed("За $5 решаем $x + y$."),
            vec![(0, SpaceBefore, true)]
        );
        assert_eq!(unclosed("пары $a$ и $b$"), vec![]);
    }

    /// Строки распознанных формул: (строка, кавычки все, без пар `\X`,
    /// конец строки внутри формулы).
    fn closed(s: &str) -> Vec<(usize, usize, usize, bool)> {
        mask_of(s)
            .inline_math
            .iter()
            .map(|l| (l.line, l.ticks, l.ticks_plain, l.open_end))
            .collect()
    }

    #[test]
    fn closed_math_lines_are_recorded() {
        assert_eq!(closed("$x$"), vec![(0, 0, 0, false)]);
        assert_eq!(closed("$`x`$"), vec![(0, 2, 2, false)]);
        // экранированная кавычка — не кавычка для линтера
        assert_eq!(closed("$\\`x$"), vec![(0, 1, 0, false)]);
        // формула пересекает строки: по записи на строку
        assert_eq!(closed("$a +\nb$"), vec![(0, 0, 0, true), (1, 0, 0, false)]);
        // в тексте ссылки: строка та же
        assert_eq!(closed("[текст\nс $x$](/u)"), vec![(1, 0, 0, false)]);
    }

    #[test]
    fn bracket_math_spans() {
        // \(…\) — инлайн, \[…\] — выключная: та же роль, что у долларов
        assert_eq!(r("\\(x^2 + y_1\\)"), m("\\(x^2 + y_1\\)"));
        assert_eq!(
            r("a \\[\\frac{a}{b}\\] b"),
            format!("a {} b", m("\\[\\frac{a}{b}\\]"))
        );
        // содержимое дословно: команды, доллары, акценты и теги не разбираются
        assert_eq!(
            r("\\(\\alpha *a* $x$ <b>\\)"),
            m("\\(\\alpha *a* $x$ &lt;b&gt;\\)")
        );
        // перенос строки внутри — как у долларов
        assert_eq!(r("\\(a +\nb\\)"), m("\\(a +\nb\\)"), "перенос — дословно");
        // за открывающей — команда с обратным слешем, скобки группы
        assert_eq!(r("\\(\\{1, 2\\}\\)"), m("\\(\\{1, 2\\}\\)"));
        // перед закрывающей пробел допустим, за ней — цифра: цены ни при чём
        assert_eq!(r("\\(x \\)"), m("\\(x \\)"));
        assert_eq!(r("\\(x\\)5"), format!("{}5", m("\\(x\\)")));
        // две формулы вплотную
        assert_eq!(
            r("\\(a\\)\\(b\\)"),
            format!("{}{}", m("\\(a\\)"), m("\\(b\\)"))
        );
    }

    #[test]
    fn brackets_without_a_pair_are_literal() {
        // `\(` — строго: открывающая вплотную к содержимому
        assert_eq!(r("\\( x\\)"), "( x)");
        assert_eq!(r("\\( x \\)"), "( x )");
        assert_eq!(r("\\(\tx\\)"), "(\tx)");
        assert_eq!(r("\\(\nx\\)"), "(\nx)");
        // а `\[` — с пробелами внутри
        assert_eq!(r("a \\[ x \\] b"), format!("a {} b", m("\\[ x \\]")));
        assert_eq!(r("\\[\nx\n\\]"), m("\\[\nx\n\\]"));
        // пустое содержимое, одни пробелы и конец текста
        assert_eq!(r("\\(\\)"), "()");
        assert_eq!(r("\\[\\]"), "[]");
        assert_eq!(r("\\[ \\]"), "[ ]");
        assert_eq!(r("\\[ \n \\]"), "[\n ]");
        assert_eq!(r("\\(x"), "(x");
        assert_eq!(r("\\["), "[");
        // `\X` внутри пропускается парами: `\\)` — не закрывающая
        assert_eq!(r("\\(x\\\\)"), "(x\\)");
        // другая скобка с слешем внутри — внешняя не закрылась; внутренняя
        // пара при этом — формула
        assert_eq!(r("\\(a \\[b\\] c\\)"), format!("(a {} c)", m("\\[b\\]")));
    }

    /// Литеральные скобки вокруг ссылки — не формула: за `\]` не стоит `(`.
    #[test]
    fn escaped_brackets_around_a_link_are_literal() {
        assert_eq!(r("\\[x\\](y)"), "[x](y)");
        assert_eq!(r("\\[фу\\]\\(бар\\)"), "[фу](бар)");
        // с пробелом после `\]` — формула
        assert_eq!(r("\\[x\\] (y)"), format!("{} (y)", m("\\[x\\]")));
    }

    /// Примеры официального spec-набора, где встречаются `\(`, `\)`, `\[`,
    /// `\]` (№12, 14, 495, 498, 500, 515, 529, 549, 550, 563, 592): всюду
    /// это экранированные скобки — расширение их не затрагивает.
    #[test]
    fn spec_brackets_stay_literal() {
        assert_eq!(
            r("\\!\\\"\\#\\$\\%\\&\\'\\(\\)\\*\\+\\,\\-\\.\\/\\:\\;\\<\\=\\>\\?\\@\\[\\\\\\]\\^\\_\\`\\{\\|\\}\\~"),
            "!&quot;#$%&amp;'()*+,-./:;&lt;=&gt;?@[\\]^_`{|}~"
        );
        assert_eq!(r("\\[not a link](/foo)"), "[not a link](/foo)");
        assert_eq!(r("[link \\[bar](/uri)"), "<a href=\"/uri\">link [bar</a>");
        assert_eq!(r("\\[foo]"), "[foo]");
        // адрес ссылки парсером не инлайнится: `\(` в нём — экранирование
        assert_eq!(r("[link](\\(foo\\))"), "<a href=\"(foo)\">link</a>");
    }

    #[test]
    fn bracket_math_precedence() {
        // код-спан раньше — скобки внутри него формулу не открывают
        assert_eq!(r("`\\(x\\)`"), "<code>\\(x\\)</code>");
        assert_eq!(r("`\\(` и `\\)`"), "<code>\\(</code> и <code>\\)</code>");
        // формула раньше: кавычки внутри — её содержимое
        assert_eq!(r("\\(`x`\\)"), m("\\(`x`\\)"));
        // `$…$` раньше — внутри него `\(` не ищем; и наоборот
        assert_eq!(r("$\\(x\\)$"), m("$\\(x\\)$"));
        assert_eq!(r("\\(a $x$ b\\)"), m("\\(a $x$ b\\)"));
        // непарный доллар не мешает: его поиск ничего не поглощает
        assert_eq!(
            r("US$5 и \\(x\\) и CA$10"),
            format!("US$5 и {} и CA$10", m("\\(x\\)"))
        );
        // акценты и ссылка — как у долларовых формул
        assert_eq!(r("*\\(x\\)*"), format!("<em>{}</em>", m("\\(x\\)")));
        assert_eq!(
            r("[ссылка \\(x^2\\)](/url)"),
            format!("<a href=\"/url\">ссылка {}</a>", m("\\(x^2\\)"))
        );
        // экранированный слеш: `\\(x\\)` — литерал `\` и обычные скобки
        assert_eq!(r("\\\\(x\\\\)"), "\\(x\\)");
    }

    #[test]
    fn many_unclosed_brackets_are_linear() {
        // абзац из одних непарных открывающих: каждый поиск останавливается
        // на ближайшей скобке с слешем, а не бежит до конца текста
        let text = "\\(a ".repeat(40_000);
        let t = std::time::Instant::now();
        let out = r(&text);
        assert_eq!(out, "(a ".repeat(40_000));
        assert!(
            t.elapsed().as_secs() < 5,
            "абзац с {} непарными `\\(` разбирался {:?}",
            40_000,
            t.elapsed()
        );
    }

    #[test]
    fn many_unclosed_dollars_are_linear() {
        // абзац из одних непарных открывающих: для жадного поиска это худший
        // случай — каждый просматривал бы весь хвост. Сейчас каждый поиск
        // останавливается на ближайшей серии
        let text = "$a ".repeat(40_000);
        let t = std::time::Instant::now();
        let found = unclosed(&text);
        assert_eq!(found.len(), 40_000, "каждый открывающий отчётнут");
        assert!(found.iter().all(|&(line, _, price)| line == 0 && !price));
        // каждый видит `$` после пробела, последний — конец текста
        assert!(found[..found.len() - 1]
            .iter()
            .all(|&(_, reason, _)| reason == Unpaired::SpaceBefore));
        assert_eq!(
            found.last().map(|&(_, reason, _)| reason),
            Some(Unpaired::NoCloser)
        );
        assert!(
            t.elapsed().as_secs() < 5,
            "абзац с {} непарными `$` разбирался {:?}",
            found.len(),
            t.elapsed()
        );
    }

    #[test]
    fn escapes_and_entities() {
        assert_eq!(r("a < b & c"), "a &lt; b &amp; c");
        assert_eq!(r("&amp; &nope; &#65;"), "&amp; &amp;nope; A");
        assert_eq!(r("x \\* y"), "x * y");
    }

    #[test]
    fn line_breaks() {
        assert_eq!(r("a\nb"), "a\nb");
        assert_eq!(r("a  \nb"), "a<br />\nb");
        assert_eq!(r("a\\\nb"), "a<br />\nb");
    }

    #[test]
    fn code_spans() {
        assert_eq!(r("`foo`"), "<code>foo</code>");
        assert_eq!(r("``foo`bar``"), "<code>foo`bar</code>");
        assert_eq!(
            r("` a  b `"),
            "<code>a  b</code>",
            "правило одного пробела срезает по краю"
        );
        assert_eq!(r("``"), "``", "незакрытая серия — literal");
        assert_eq!(r("`unclosed"), "`unclosed");
        assert_eq!(r("`a\nb`"), "<code>a b</code>");
    }

    #[test]
    fn autolinks() {
        assert_eq!(
            r("<https://example.com>"),
            "<a href=\"https://example.com\">https://example.com</a>"
        );
        assert_eq!(
            r("<mail@example.com>"),
            "<a href=\"mailto:mail@example.com\">mail@example.com</a>"
        );
        assert_eq!(r("<a b>"), "&lt;a b&gt;");
        assert_eq!(r("<>"), "&lt;&gt;");
        assert_eq!(
            r("<m:abc>"),
            "&lt;m:abc&gt;",
            "односимвольная схема — не автолинк"
        );
        assert_eq!(
            r("<javascript:alert(1)>"),
            "&lt;javascript:alert(1)&gt;",
            "опасная схема не становится ссылкой"
        );
    }

    #[test]
    fn emphasis_flanking() {
        assert_eq!(r("*foo*"), "<em>foo</em>");
        assert_eq!(r("**foo**"), "<strong>foo</strong>");
        assert_eq!(
            r("a*foo*b"),
            "a<em>foo</em>b",
            "звёздочка внутрисловная — можно"
        );
        assert_eq!(
            r("a_foo_b"),
            "a_foo_b",
            "подчёркивание внутрисловное — нельзя"
        );
        assert_eq!(r("***foo***"), "<em><strong>foo</strong></em>");
        assert_eq!(r("****foo****"), "<strong><strong>foo</strong></strong>");
        assert_eq!(r("*foo bar*"), "<em>foo bar</em>");
        assert_eq!(r("**foo bar**"), "<strong>foo bar</strong>");
        // кратность 3
        assert_eq!(r("*foo**bar*"), "<em>foo**bar</em>");
        assert_eq!(r("***foo** bar*"), "<em><strong>foo</strong> bar</em>");
        assert_eq!(r("~~x~~"), "<del>x</del>");
        assert_eq!(r("~~~x~~~"), "~~~x~~~", "больше двух тильд — literal");
    }

    #[test]
    fn links_and_images() {
        assert_eq!(
            r("[text](https://example.com/x)"),
            "<a href=\"https://example.com/x\">text</a>"
        );
        assert_eq!(
            r_ref("[foo][bar]", &[("bar", "/url")]),
            "<a href=\"/url\">foo</a>"
        );
        assert_eq!(
            r_ref("[foo]", &[("foo", "/url")]),
            "<a href=\"/url\">foo</a>"
        );
        assert_eq!(
            r_ref("[foo][]", &[("foo", "/url")]),
            "<a href=\"/url\">foo</a>"
        );
        assert_eq!(
            r("![alt](/img.png)"),
            "<img src=\"/img.png\" alt=\"alt\" />"
        );
        assert_eq!(
            r("![alt *em*](/i.png)"),
            "<img src=\"/i.png\" alt=\"alt em\" />",
            "alt — текстовая проекция"
        );
        assert_eq!(
            r("![foo ![bar](/url)](/url2)"),
            "<img src=\"/url2\" alt=\"foo bar\" />",
            "вложенная картинка даёт свой alt"
        );
        // заголовок
        assert_eq!(r("[t](/u \"ti\")"), "<a href=\"/u\" title=\"ti\">t</a>");
        // пустой адрес валиден
        assert_eq!(r("[t](<>)"), "<a href=\"\">t</a>");
        // внутренняя ссылка выигрывает: внешняя не собирается, её «[» остаётся
        assert_eq!(r("[[a](/u)](/v)"), "[<a href=\"/u\">a</a>](/v)");
        // опасная схема — не ссылка, весь текст literal
        assert_eq!(r("[x](javascript:alert(1))"), "[x](javascript:alert(1))");
    }
}
