//! Блочный уровень парсера — верный порт md-editor.js:504–1041.
//!
//! Построчный рекурсивный спуск по модели эталонной реализации CommonMark:
//! фиксированный порядок распознавания блоков, ленивые продолжения абзацев
//! (LAZY_MARK), два прохода для определений ссылок (collect), потолок
//! глубины контейнеров 50. Списки (parseList) и GFM-таблицы добавляются в M3.

use std::cell::RefCell;

use crate::inline::{render_inline_tracked, render_para_parts, DollarLint, ParaPart};
use crate::tabs::Tabs;
use crate::util::{
    contains_unescaped_bracket, esc, is_blank_line, js_trim, normalize_label, unescape_string,
};

/// Маркер «строка попала в блок ленивым продолжением абзаца»: по спеке такая
/// строка — только текст; setext-подчёркиванием или блоком она стать не может.
/// Безопасно: входные NUL заменены на U+FFFD до разбора.
pub const LAZY_MARK: char = '\u{0}';

/* ===== Определения ссылок ===== */

#[derive(Default)]
pub struct Refs {
    pub map: std::collections::HashMap<String, RefDef>,
}

pub struct RefDef {
    pub url: String,
    pub title: Option<String>,
}

/* ===== Маска дословных зон для линтера (M5) ===== */

/// Незакрытый забор кода — данные для линтера и автофикса. Автофикс ставит
/// закрыватель по ним, а не по своему линейному скану: второй сканер
/// расходился с парсером и портил корректные блоки.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UnclosedFence {
    /// строка документа — открыватель
    pub open: usize,
    /// строка документа — сразу за последней содержательной строкой блока
    /// (хвостовые пустые строки контейнера остаются за закрывателем)
    pub end: usize,
    /// знак и длина ограждения открывателя: закрыватель той же длины
    pub ch: u8,
    pub len: usize,
}

#[derive(Default)]
pub struct Mask {
    /// строки внутри кода: забор или блок с отступом
    pub fenced: Vec<bool>,
    pub unclosed: Vec<UnclosedFence>,
    /// строки внутри блока формулы `$$` или `\[` — та же дословная зона, что и забор
    pub math: Vec<bool>,
    /// незакрытый блок формулы: (строка открывателя, строка сразу за блоком) —
    /// абсолютные; вторая нужна автофиксу, чтобы поставить закрывающую
    pub unclosed_math: Vec<(usize, usize)>,
    /// непарный открывающий `$` в абзаце, заголовке или ячейке: (абсолютная
    /// строка, почему не закрылся, сразу за `$` цифра — похоже на цену);
    /// с повторами — по числу открывающих
    pub unclosed_dollar: Vec<(usize, Unpaired, bool)>,
    /// строки инлайн-формул — по одной записи на строку формулы: что линтеру
    /// и автофиксу нельзя считать содержимым строки
    pub inline_math: Vec<MathLine>,
    /// то же для код-спанов (включая однострочные): их кавычки — содержимое
    /// кода, а не незакрытый код-спан, и хвостовые пробелы на стыке не правятся
    pub inline_code: Vec<MathLine>,
}

/// Почему открывающий `$` не стал формулой. Первая же серия `$` внутри
/// обязана быть закрывающей: иначе формулы нет (как в Pandoc), и причина
/// отказа относится к этой серии.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unpaired {
    /// закрывающего нет — ни одного `$` дальше в тексте блока
    NoCloser,
    /// `$` стоит после пробельного символа
    SpaceBefore,
    /// `$` стоит перед цифрой
    DigitAfter,
}

/// Дословная инлайн-зона (формула или код-спан) на строке документа: строка
/// может заходить в неё целиком или начинаться/кончаться внутри (зона
/// пересекает строки).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MathLine {
    /// абсолютная строка
    pub line: usize,
    /// обратные кавычки в части зоны на этой строке — все
    pub ticks: usize,
    /// те же кавычки после снятия пар `\X`: так их считает линтер
    pub ticks_plain: usize,
    /// строка кончается внутри зоны — она продолжается на следующей
    pub open_end: bool,
    /// часть зоны на этой строке — её фрагмент текста: линтер и автофикс
    /// находят его в строке документа и получают диапазон дословных байтов
    pub text: String,
}

pub struct BlockCtx<'c> {
    pub origin: &'c [i64],
    pub mask: Option<&'c RefCell<Mask>>,
}

pub struct BlockOpts<'a, 'c> {
    pub refs: &'a mut Refs,
    pub tight: bool,
    pub depth: usize,
    pub collect: bool,
    pub ctx: Option<BlockCtx<'c>>,
}

/* ===== Мелкие предикаты строк ===== */

/// Число ведущих пробелов (JS /^ */; пробелы ASCII — байты = единицы).
pub fn leading_spaces(l: &str) -> usize {
    l.bytes().take_while(|&b| b == b' ').count()
}

/// Хвостовые пробелы/табы (JS /[ \t]+$/).
pub fn trim_end_sp(s: &str) -> &str {
    s.trim_end_matches([' ', '\t'])
}

fn strip_quote_prefix(s: &str) -> Option<&str> {
    let b = s.as_bytes();
    let mut j = 0;
    while j < 3 && b.get(j) == Some(&b' ') {
        j += 1;
    }
    if b.get(j) != Some(&b'>') {
        return None;
    }
    let mut k = j + 1;
    if b.get(k) == Some(&b' ') {
        k += 1;
    }
    Some(&s[k..])
}

fn is_quote_line(l: &str) -> bool {
    let b = l.as_bytes();
    let mut j = 0;
    while j < 3 && b.get(j) == Some(&b' ') {
        j += 1;
    }
    b.get(j) == Some(&b'>')
}

/// Тематический разрыв: /^ {0,3}(?:[-*] *){3,}$/ и _-вариант.
pub fn is_thematic(l: &str) -> bool {
    let b = l.as_bytes();
    let mut j = 0;
    while j < 3 && b.get(j) == Some(&b' ') {
        j += 1;
    }
    let c = match b.get(j) {
        Some(&c @ (b'-' | b'*' | b'_')) => c,
        _ => return false,
    };
    let mut units = 0;
    let mut k = j;
    while k < b.len() && b[k] == c {
        units += 1;
        k += 1;
        while k < b.len() && b[k] == b' ' {
            k += 1;
        }
    }
    units >= 3 && k == b.len()
}

/// ATX-прерыватель: /^ {0,3}#{1,6}(?:[ \t]|$)/
pub fn atx_interrupt(l: &str) -> bool {
    match atx_hashes(l) {
        Some(n) => matches!(l.as_bytes().get(n), None | Some(b' ' | b'\t')),
        None => false,
    }
}

/// Позиция после 1–6 «#» в начале строки (после ≤3 пробелов), если строка
/// начинается с заголовочной решётки; иначе None.
fn atx_hashes(l: &str) -> Option<usize> {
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
        None
    } else {
        Some(j + n)
    }
}

/// paraOpenAfter-проверка заголовка: /^ {0,3}#{1,6}[ \t]/ — требует пробел после.
fn atx_head_ws(l: &str) -> bool {
    match atx_hashes(l) {
        Some(n) => matches!(l.as_bytes().get(n), Some(b' ' | b'\t')),
        None => false,
    }
}

/// /^ {0,3}(=+|-+)[ \t]*$/ → 1 для «=», 2 для «-»
fn is_setext_underline(l: &str) -> Option<u8> {
    let b = l.as_bytes();
    let mut j = 0;
    while j < 3 && b.get(j) == Some(&b' ') {
        j += 1;
    }
    let c = match b.get(j) {
        Some(&c @ (b'=' | b'-')) => c,
        _ => return None,
    };
    let mut n = 0;
    while b.get(j + n) == Some(&c) {
        n += 1;
    }
    let mut k = j + n;
    while matches!(b.get(k), Some(b' ' | b'\t')) {
        k += 1;
    }
    if k == b.len() {
        Some(if c == b'=' { 1 } else { 2 })
    } else {
        None
    }
}

/// ATX-заголовок целиком, форма 1 (md-editor.js:917):
/// /^ {0,3}(#{1,6})(?:[ \t]+#+)?[ \t]*$/ — без содержимого или с закрывающей серией.
/// Возвращает позицию после серии решёток.
fn match_atx_empty(l: &str) -> Option<usize> {
    let hashes_end = atx_hashes(l)?;
    let b = l.as_bytes();
    // группа [ \t]+#+ : пробелы, решётки, затем только пробелы до конца
    let mut t = hashes_end;
    while matches!(b.get(t), Some(b' ' | b'\t')) {
        t += 1;
    }
    if t > hashes_end && b.get(t) == Some(&b'#') {
        let mut t2 = t;
        while b.get(t2) == Some(&b'#') {
            t2 += 1;
        }
        let mut t3 = t2;
        while matches!(b.get(t3), Some(b' ' | b'\t')) {
            t3 += 1;
        }
        if t3 == b.len() {
            return Some(hashes_end);
        }
    }
    // группа отсутствует: только пробелы до конца
    let mut t4 = hashes_end;
    while matches!(b.get(t4), Some(b' ' | b'\t')) {
        t4 += 1;
    }
    if t4 == b.len() {
        Some(hashes_end)
    } else {
        None
    }
}

/// ATX-заголовок, форма 2 (md-editor.js:920):
/// /^ {0,3}(#{1,6})[ \t]+(.*?)(?:[ \t]+#+)?[ \t]*$/ — ленивое содержимое.
fn match_atx_content(l: &str) -> Option<(usize, &str)> {
    let b = l.as_bytes();
    let hashes_end = atx_hashes(l)?;
    let mut k = hashes_end;
    if !matches!(b.get(k), Some(b' ' | b'\t')) {
        return None;
    }
    while matches!(b.get(k), Some(b' ' | b'\t')) {
        k += 1;
    }
    // ленивое .*? : минимальное содержимое, за которым следует
    // (?:[ \t]+#+)?[ \t]*$ — группа пробуется до пустого хвоста
    let mut m = k;
    loop {
        let tail = &l[m..];
        // вариант с группой: [ \t]+#+[ \t]*$
        let mut t = 0;
        let mut saw_sp = false;
        while matches!(tail.as_bytes().get(t), Some(b' ' | b'\t')) {
            t += 1;
            saw_sp = true;
        }
        if saw_sp && tail.as_bytes().get(t) == Some(&b'#') {
            let mut t2 = t;
            while tail.as_bytes().get(t2) == Some(&b'#') {
                t2 += 1;
            }
            if tail[t2..].bytes().all(|c| c == b' ' || c == b'\t') {
                return Some((hashes_end, &l[k..m]));
            }
        }
        // вариант без группы: [ \t]*$
        if tail.bytes().all(|c| c == b' ' || c == b'\t') {
            return Some((hashes_end, &l[k..m]));
        }
        if m == b.len() {
            return None;
        }
        // шаг на символ (граница байтов соблюдена: m внутри l)
        let mut n = m + 1;
        while n < b.len() && (b[n] & 0xC0) == 0x80 {
            n += 1;
        }
        m = n;
    }
}

/// Маркер списка на уровне строки содержимого (вложенный список открывается):
/// /^ {0,3}(?:[-*+]|\d{1,9}[.)])(?:[ \t]+|$)/
pub fn is_list_marker_line(l: &str) -> bool {
    list_marker_rest(l).is_some()
}

/// /^ {0,3}(?:[-*+]|\d{1,9}[.)])(?:[ \t]+(.*))?$/ → Option<Option<хвост>>
/// None — маркера нет; Some(None) — маркер в конце строки (без группы);
/// Some(Some(rest)) — группа есть, rest — содержимое после пробельного прогона.
fn list_marker_rest(l: &str) -> Option<Option<&str>> {
    let b = l.as_bytes();
    let mut j = 0;
    while j < 3 && b.get(j) == Some(&b' ') {
        j += 1;
    }
    let content_from = match b.get(j) {
        Some(b'-' | b'*' | b'+') => j + 1,
        Some(c) if c.is_ascii_digit() => {
            let mut r = 0;
            while r < 9 && b.get(j + r).map(|c| c.is_ascii_digit()).unwrap_or(false) {
                r += 1;
            }
            // \d{1,9}: больше 9 цифр — совпадения нет (откат не спасает);
            // разделитель обязан идти сразу за цифрами
            if r == 0 || r > 9 || !matches!(b.get(j + r), Some(b'.' | b')')) {
                return None;
            }
            j + r + 1
        }
        _ => return None,
    };
    match b.get(content_from) {
        None => Some(None),
        Some(b' ' | b'\t') => {
            let mut k = content_from;
            while matches!(b.get(k), Some(b' ' | b'\t')) {
                k += 1;
            }
            Some(Some(&l[k..]))
        }
        Some(_) => None,
    }
}

/// Открыт ли после этой строки абзац в самом глубоком контейнере (md-editor.js:714).
pub fn para_open_after(l: &str) -> bool {
    if js_trim(l).is_empty() {
        return false;
    }
    let mut s = l;
    loop {
        if let Some(rest) = strip_quote_prefix(s) {
            s = rest;
            if js_trim(s).is_empty() {
                return false;
            }
            continue;
        }
        if s.as_bytes().starts_with(b"    ") {
            return false;
        }
        if crate::blocks::fence_at(s).is_some() || math_open_at(s).is_some() {
            return false;
        }
        if atx_head_ws(s) {
            return false;
        }
        if is_thematic(s) {
            return false;
        }
        match list_marker_rest(s) {
            // Some(None): маркер без содержимого — абзац не открыт;
            // Some(Some("")): пустой хвост — тоже
            Some(rest) => match rest {
                None => return false,
                Some(r) => {
                    if js_trim(r).is_empty() {
                        return false;
                    }
                    s = r;
                }
            },
            None => return true,
        }
    }
}

/// Прерыватели (md-editor.js:691–707): блок кода с отступом прервать абзац не
/// может; нумерованный список — только со стартовым номером 1; маркированный —
/// только непустым пунктом. Блок формулы прерывает абзац как забор.
pub fn interrupts_non_list(l: &str, next: Option<&str>) -> bool {
    if fence_at(l).is_some() || math_open_at(l).is_some() {
        return true;
    }
    if atx_interrupt(l) {
        return true;
    }
    if is_quote_line(l) {
        return true;
    }
    if is_thematic(l) {
        return true;
    }
    // GFM-таблица прерывает абзац
    if let Some(n) = next {
        if l.contains('|') && is_table_sep(n) && split_cells(l).len() == split_cells(n).len() {
            return true;
        }
    }
    false
}

fn bullet_interrupt(l: &str) -> bool {
    let b = l.as_bytes();
    let mut j = 0;
    while j < 3 && b.get(j) == Some(&b' ') {
        j += 1;
    }
    if !matches!(b.get(j), Some(b'-' | b'*' | b'+')) {
        return false;
    }
    let mut k = j + 1;
    if !matches!(b.get(k), Some(b' ' | b'\t')) {
        return false;
    }
    while matches!(b.get(k), Some(b' ' | b'\t')) {
        k += 1;
    }
    // \S: символ есть и не JS-пробел
    match l[k..].chars().next() {
        Some(c) => !crate::util::is_js_ws(c),
        None => false,
    }
}

fn ordered1_interrupt(l: &str) -> bool {
    let b = l.as_bytes();
    let mut j = 0;
    while j < 3 && b.get(j) == Some(&b' ') {
        j += 1;
    }
    if b.get(j) != Some(&b'1') || !matches!(b.get(j + 1), Some(b'.' | b')')) {
        return false;
    }
    let mut k = j + 2;
    if !matches!(b.get(k), Some(b' ' | b'\t')) {
        return false;
    }
    while matches!(b.get(k), Some(b' ' | b'\t')) {
        k += 1;
    }
    match l[k..].chars().next() {
        Some(c) => !crate::util::is_js_ws(c),
        None => false,
    }
}

pub fn interrupts_paragraph(l: &str, next: Option<&str>) -> bool {
    if interrupts_non_list(l, next) {
        return true;
    }
    if bullet_interrupt(l) {
        return true;
    }
    if ordered1_interrupt(l) {
        return true;
    }
    false
}

/* ===== Определения ссылок (md-editor.js:585–690) ===== */

struct LinkDefScan {
    label: String,
    dest: String,
    title: Option<String>,
    lines: usize,
}

/// scanLinkDef: многострочный разбор «[метка]: адрес "заголовок"» с начала
/// абзаца; метка может занимать несколько строк, адрес отделён пробелами
/// (с одним переносом), заголовок расширяется на строки.
/// Сканер адреса ссылки — общий для inline `[x](…)` и определений `[x]: …`.
/// Угловая форма `<…>`: без переносов и неэкранированных `<`, пробелы можно;
/// голая: кончается первым пробелом (пробелов внутри не бывает вовсе —
/// «foo(a b)» не адрес), скобки сбалансированы. Возвращает
/// (адрес, конец, угловая форма — пустой адрес в ней валиден)
pub(crate) fn scan_link_dest(s: &str, k: usize) -> Option<(String, usize, bool)> {
    let b = s.as_bytes();
    if b.get(k) == Some(&b'<') {
        let mut j = k + 1;
        while j < b.len() {
            let c = b[j];
            if c == b'\n' {
                return None; // в угловом адресе переноса быть не может
            }
            if c == b'\\' {
                j += 2;
                continue;
            }
            if c == b'<' {
                return None;
            }
            if c == b'>' {
                return Some((s[k + 1..j].to_string(), j + 1, true));
            }
            j += 1;
        }
        return None;
    }
    let mut bal = 0i64;
    let mut d = String::new();
    let mut j = k;
    while j < b.len() {
        let c = b[j];
        if c == b'\\' && j + 1 < b.len() {
            // экранирование переносится целиком: слеш и СИМВОЛ за ним
            let next = s[j + 1..].chars().next().unwrap();
            d.push('\\');
            d.push(next);
            j += 1 + next.len_utf8();
            continue;
        }
        if crate::util::is_ascii_ws(c as char) {
            break;
        }
        if c == b'(' {
            bal += 1;
            d.push('(');
            j += 1;
            continue;
        }
        if c == b')' {
            if bal == 0 {
                break;
            }
            bal -= 1;
            d.push(')');
            j += 1;
            continue;
        }
        let ch_len = s[j..].chars().next().map(char::len_utf8).unwrap_or(1);
        d.push_str(&s[j..j + ch_len]);
        j += ch_len;
    }
    if bal != 0 {
        return None; // незакрытые скобки в адресе
    }
    Some((d, j, false))
}

fn scan_link_def(s: &str) -> Option<LinkDefScan> {
    let b = s.as_bytes();
    let mut i = 0;
    while i < 3 && b.get(i) == Some(&b' ') {
        i += 1;
    }
    if b.get(i) != Some(&b'[') {
        return None;
    }
    let mut depth = 1i64;
    let mut label_end = None;
    let mut j = i + 1;
    while j < b.len() {
        if b[j] == b'\\' {
            j += 2;
            continue;
        }
        if b[j] == b'[' {
            depth += 1;
        } else if b[j] == b']' {
            depth -= 1;
            if depth == 0 {
                label_end = Some(j);
                break;
            }
        }
        j += 1;
    }
    let label_end = label_end?;
    let label = s[i + 1..label_end].to_string();
    if js_trim(&label).is_empty() || contains_unescaped_bracket(&label) {
        return None;
    }
    let mut k = label_end + 1;
    if b.get(k) != Some(&b':') {
        return None;
    }
    k += 1;
    // пробелы/отступы (и один перенос строки) до адреса
    let mut saw_nl = false;
    while k < b.len() {
        match b[k] {
            b' ' | b'\t' => k += 1,
            b'\n' if !saw_nl => {
                saw_nl = true;
                k += 1;
            }
            _ => break,
        }
    }
    // адрес — общий сканер с inline-ссылкой: одна арифметика запрещённых
    // знаков у обеих форм
    let dest: String;
    match scan_link_dest(s, k) {
        // пустой адрес валиден только в угловой форме (`[foo]: <>`)
        Some((d, next, angle)) if angle || !d.is_empty() => {
            dest = d;
            k = next;
        }
        _ => return None,
    }
    // заголовок — пробуем, только если после адреса есть пробелы (или перенос)
    let mut title = None;
    let mut k_try = k;
    while matches!(b.get(k_try), Some(b' ' | b'\t')) {
        k_try += 1;
    }
    if b.get(k_try) == Some(&b'\n') {
        k_try += 1;
        while matches!(b.get(k_try), Some(b' ' | b'\t')) {
            k_try += 1;
        }
    }
    if k_try > k && matches!(b.get(k_try), Some(b'"' | b'\'' | b'(')) {
        let open_ch = b[k_try];
        let close_ch = if open_ch == b'(' { b')' } else { open_ch };
        let mut t = String::new();
        let mut closed = false;
        let mut bal2 = 0i64;
        let mut j = k_try + 1;
        while j < b.len() {
            let c = b[j];
            if c == b'\\' && j + 1 < b.len() {
                let next = s[j + 1..].chars().next().unwrap();
                t.push('\\');
                t.push(next);
                j += 1 + next.len_utf8();
                continue;
            }
            if open_ch == b'(' && c == b'(' {
                bal2 += 1;
                t.push('(');
                j += 1;
                continue;
            }
            if c == close_ch {
                if bal2 > 0 {
                    bal2 -= 1;
                    t.push(close_ch as char);
                    j += 1;
                    continue;
                }
                closed = true;
                break;
            }
            let ch_len = s[j..].chars().next().map(char::len_utf8).unwrap_or(1);
            t.push_str(&s[j..j + ch_len]);
            j += ch_len;
        }
        if closed {
            let mut k_t = j + 1;
            while matches!(b.get(k_t), Some(b' ' | b'\t')) {
                k_t += 1;
            }
            if k_t >= b.len() || b[k_t] == b'\n' {
                title = Some(t);
                k = k_t;
            }
        }
    }
    if title.is_none() {
        // без заголовка: до конца строки только пробелы/табуляция
        while matches!(b.get(k), Some(b' ' | b'\t')) {
            k += 1;
        }
        if k < b.len() && b[k] != b'\n' {
            return None;
        }
    }
    // съедено строк: по числу переводов (+1, если конец пришёлся на EOF)
    let mut newlines = s[..k].bytes().filter(|&c| c == b'\n').count();
    if k < b.len() {
        // виртуальный разделитель «\n» между строками объединённого текста
        newlines += 1;
    }
    let lines = newlines + if k >= b.len() { 1 } else { 0 };
    Some(LinkDefScan {
        label,
        dest,
        title,
        lines,
    })
}

/// peelLinkDefs: первое определение метки выигрывает (по спеке).
pub fn peel_link_defs(lines: &[String], refs: &mut Refs) -> usize {
    let mut n = 0;
    while n < lines.len() {
        let joined = lines[n..].join("\n");
        let Some(d) = scan_link_def(&joined) else {
            break;
        };
        let id = normalize_label(&d.label);
        if !id.is_empty() && !refs.map.contains_key(&id) {
            refs.map.insert(
                id,
                RefDef {
                    url: d.dest,
                    title: d.title,
                },
            );
        }
        n += d.lines;
    }
    n
}

/* ===== Заборы кода и ячейки таблиц (M1) ===== */

/// Открытый забор кода (md-editor.js:574–580).
#[derive(Debug, Clone, PartialEq)]
pub struct Fence {
    pub ch: u8,
    pub len: usize,
    pub info: String,
}

/// fenceAt: ```-забор не допускает бэктиков в info-строке, ~~~ — любые.
pub fn fence_at(line: &str) -> Option<Fence> {
    let b = line.as_bytes();
    let mut j = 0;
    while j < 3 && b.get(j) == Some(&b' ') {
        j += 1;
    }
    match b.get(j)? {
        b'`' => {
            let mut n = 0;
            while b.get(j + n) == Some(&b'`') {
                n += 1;
            }
            if n >= 3 && !line[j + n..].contains('`') {
                let mut k = j + n;
                while matches!(b.get(k), Some(b' ' | b'\t')) {
                    k += 1;
                }
                return Some(Fence {
                    ch: b'`',
                    len: n,
                    info: line[k..].to_string(),
                });
            }
            None
        }
        b'~' => {
            let mut n = 0;
            while b.get(j + n) == Some(&b'~') {
                n += 1;
            }
            if n >= 3 {
                let mut k = j + n;
                while matches!(b.get(k), Some(b' ' | b'\t')) {
                    k += 1;
                }
                return Some(Fence {
                    ch: b'~',
                    len: n,
                    info: line[k..].to_string(),
                });
            }
            None
        }
        _ => None,
    }
}

/// closesFence: тот же символ, длина не меньше открывающей, только пробелы/табы после.
pub fn closes_fence(line: &str, f: &Fence) -> bool {
    let b = line.as_bytes();
    let mut j = 0;
    while j < 3 && b.get(j) == Some(&b' ') {
        j += 1;
    }
    let c = match b.get(j) {
        Some(&c @ (b'`' | b'~')) => c,
        _ => return false,
    };
    if c != f.ch {
        return false;
    }
    let mut n = 0;
    while b.get(j + n) == Some(&c) {
        n += 1;
    }
    if n < 3 || n < f.len {
        return false;
    }
    let mut k = j + n;
    while matches!(b.get(k), Some(b' ' | b'\t')) {
        k += 1;
    }
    k == b.len()
}

/* ===== Блоки формул ($$ и \[): по смыслу — код-фенс ===== */

/// Открывающая строка блока формулы: `$$` или `\[` с отступом до 3 пробелов —
/// либо отдельной строкой, либо вместе с закрывающей парой на той же строке.
pub enum MathOpen<'a> {
    Multi,
    /// содержимое однострочного блока — между парами, обрезанное по краям
    OneLine(&'a str),
}

/// Разделитель блока формулы в начале строки (отступ до 3 пробелов):
/// позиция сразу за ним и второй его байт — `$`, `[` или `]`.
fn delim_at(line: &str) -> Option<(usize, u8)> {
    let b = line.as_bytes();
    let mut j = 0;
    while j < 3 && b.get(j) == Some(&b' ') {
        j += 1;
    }
    match (b.get(j), b.get(j + 1)) {
        (Some(b'$'), Some(b'$')) => Some((j + 2, b'$')),
        (Some(b'\\'), Some(c @ (b'[' | b']'))) => Some((j + 2, *c)),
        _ => None,
    }
}

fn only_spaces(s: &str) -> bool {
    s.bytes().all(|c| c == b' ' || c == b'\t')
}

/// Закрывающая строка многострочного блока формулы: только `$$` или `\]`
/// и пробелы. Какой парой блок открыт, здесь не помнят: `\[ … $$` и
/// `$$ … \]` закрываются первой подошедшей.
pub fn math_close_line(line: &str) -> bool {
    delim_at(line).is_some_and(|(k, c)| c != b'[' && only_spaces(&line[k..]))
}

/// Первая закрывающая пара — `$$` или `\]`; `\X` пропускаются парами, как в
/// инлайн-сканере формул, так что `\\]` — не закрывающая.
fn first_close(s: &str, close: &str) -> Option<usize> {
    let b = s.as_bytes();
    let mut j = 0;
    while j + 2 <= b.len() {
        if &b[j..j + 2] == close.as_bytes() {
            return Some(j);
        }
        j += if b[j] == b'\\' { 2 } else { 1 };
    }
    None
}

/// Открывающая строка блока формулы. Серия `$$` (или `\[`), за которой идёт
/// текст, открывает блок только если формула закрывается на той же строке:
/// закрывающая пара — первая (неэкранированная), после неё только пробелы.
/// `$$x = 1` без закрывающей — обычный текст, а не блок, иначе строка
/// прозы, начатая с `$$`, глотала бы всё до конца документа. И две пары
/// на строке (`$$a$$ и $$b$$`) — абзац с двумя инлайн-формулами, а не
/// блок, проглотивший текст между ними. Для `\[` ещё два отказа: `\[ \]` —
/// литеральные пустые скобки, `\[\\…` — экранированный слеш.
pub fn math_open_at(line: &str) -> Option<MathOpen<'_>> {
    let (k, c) = delim_at(line)?;
    if c == b']' {
        return None;
    }
    let close = if c == b'[' { "\\]" } else { "$$" };
    let rest = &line[k..];
    if only_spaces(rest) {
        return Some(MathOpen::Multi);
    }
    if c == b'[' && rest.starts_with("\\\\") {
        return None;
    }
    let end = first_close(rest, close)?;
    if !only_spaces(&rest[end + 2..]) {
        return None;
    }
    let content = trim_end_sp(rest[..end].trim_start_matches([' ', '\t']));
    (c == b'$' || !content.is_empty()).then_some(MathOpen::OneLine(content))
}

/// Строка абзаца: без метки ленивой строки и блочного отступа.
fn para_line(l: &str) -> &str {
    l.strip_prefix(LAZY_MARK)
        .unwrap_or(l)
        .trim_start_matches([' ', '\t'])
}

/// Строка из одних `$$` (с отступом до 3 пробелов).
fn lone_dollars(line: &str) -> bool {
    matches!(delim_at(line), Some((k, b'$')) if only_spaces(&line[k..]))
}

/// Абзац с открытым разделителем `$$…` или `\[…`: прерыватель (список,
/// заголовок и т.п.), вставший между открывателем и закрывающей, не рвёт
/// блок, если пара подтверждается дальше — до пустой строки. `Some(j)` —
/// строка `lines`, на которой пара закрылась; строки `from..=j` остаются
/// абзацем, и рендер режет их на текст и выключную формулу. Непарный `$$x`
/// без закрывателя абзац не поглощает: `None` — прерыватель рвёт как раньше
fn display_pair_end(
    buf: &[String],
    scan_from: usize,
    from: usize,
    lines: &[String],
    tabs: &Tabs,
    refs: &Refs,
) -> Option<usize> {
    let mut joined = buf[scan_from..].join("\n");
    for (j, line) in lines[from..].iter().enumerate() {
        let l = tabs.expand(line);
        if is_blank_line(&l) {
            return None; // через пустую строку пара не тянется
        }
        if !joined.is_empty() {
            joined.push('\n');
        }
        joined.push_str(para_line(&l));
        if crate::inline::display_pair_closed(&joined, refs) {
            return Some(from + j);
        }
    }
    None
}

/// Текст абзаца, открытого на конце `lines`: строки от `scan_from`, а если
/// дальше них есть граница абзаца, то от неё. Граница — пустая строка или
/// строка, открывающая другой блок (она не бывает строкой абзаца).
fn open_para(lines: &[String], scan_from: usize) -> String {
    let mut from = scan_from.min(lines.len());
    let mut k = lines.len();
    while k > from {
        k -= 1;
        let l = para_line(&lines[k]);
        if js_trim(l).is_empty() || interrupts_paragraph(l, None) {
            from = k + 1;
            break;
        }
    }
    lines[from..]
        .iter()
        .map(|l| para_line(l))
        .collect::<Vec<_>>()
        .join("\n")
}

/// Закрывает ли строка `line` — одинокая `$$` — выключную пару, открытую
/// строками абзаца в `buf`. Такая строка остаётся в абзаце: формула
/// пересекает строки, и абзац рвётся вокруг неё на блоки. Без открытой пары
/// строка — открыватель блока формулы, как в 0.7.0. Проверяет инлайн-разбор
/// (`inline::closes_display`), вторых правил нет.
///
/// `scan_from` — строка `buf`, с которой абзац ещё не проверен: после
/// закрытой пары сканер в исходном состоянии, так что каждая строка попадает
/// в проверку не больше раза и разбор остаётся линейным.
fn closes_open_display(buf: &[String], scan_from: usize, line: &str, refs: &Refs) -> bool {
    if !lone_dollars(line) {
        return false;
    }
    let para = open_para(buf, scan_from);
    // без открывателя в абзаце пары нет — и инлайн-разбора не нужно
    if !para.contains("$$") && !para.contains("\\[") {
        return false;
    }
    crate::inline::closes_display(&para, para_line(line), refs)
}

/// Содержимое дословного блока (забор кода, блок формулы): строки теряют
/// отступ до уровня открывателя.
fn verbatim_content(tabs: &Tabs, buf: &[&String], indent: usize) -> String {
    let content: Vec<String> = buf
        .iter()
        .map(|l| {
            let ex = tabs.expand(l);
            let lead = leading_spaces(&ex);
            ex[lead.min(indent)..].to_string()
        })
        .collect();
    format!(
        "{}{}",
        content.join("\n"),
        if content.is_empty() { "" } else { "\n" }
    )
}

/// splitCells (md-editor.js:504–522): GFM-разбор строки таблицы на ячейки.
pub fn split_cells(line: &str) -> Vec<String> {
    let mut l = js_trim(line).to_string();
    if l.starts_with('|') {
        l = l[1..].to_string();
    }
    if l.ends_with('|') {
        let b = l.as_bytes();
        let mut bs = 0;
        let mut k = b.len().saturating_sub(2);
        while b.get(k) == Some(&b'\\') {
            bs += 1;
            if k == 0 {
                break;
            }
            k -= 1;
        }
        if bs % 2 == 0 {
            l = l[..l.len() - 1].to_string();
        }
    }
    let mut cells = Vec::new();
    let mut cur = String::new();
    let mut chars = l.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\\' {
            // `\|` — литеральная черта в ячейке: разделителем не была и
            // остаётся символом содержимого, слеш снимается до инлайн-разбора
            // (иначе он выживал внутри код-спана ячейки). Прочие `\X` — пары
            if chars.peek() == Some(&'|') {
                chars.next();
                cur.push('|');
                continue;
            }
            cur.push(c);
            if let Some(&nc) = chars.peek() {
                cur.push(nc);
                chars.next();
            }
            continue;
        }
        if c == '|' {
            cells.push(js_trim(&cur).to_string());
            cur.clear();
            continue;
        }
        cur.push(c);
    }
    cells.push(js_trim(&cur).to_string());
    cells
}

/// Таблица кончается пустой строкой или началом другого блока уровня:
/// забор, блок/строка формулы, ATX-заголовок, цитата, список, тематический
/// разрыв, код с отступом (GFM spec). Строка без `|` таблицей продолжается
pub(crate) fn stops_table(l: &str) -> bool {
    if js_trim(l).is_empty() {
        return true;
    }
    if leading_spaces(l) >= 4 {
        return true;
    }
    fence_at(l).is_some()
        || matches!(math_open_at(l), Some(MathOpen::Multi))
        || match_atx_empty(l).is_some()
        || match_atx_content(l).is_some()
        || is_thematic(l)
        || is_quote_line(l)
        || item_head(l).is_some()
}

/// isTableSep: линейная проверка (в JS регулярка давала катастрофический бэктрекинг).
pub fn is_table_sep(l: &str) -> bool {
    if !l.contains('-') {
        return false;
    }
    split_cells(l).iter().all(|c| {
        let b = c.as_bytes();
        let mut k = 0;
        if b.get(k) == Some(&b':') {
            k += 1;
        }
        let mut dashes = 0;
        while b.get(k) == Some(&b'-') {
            k += 1;
            dashes += 1;
        }
        if dashes == 0 {
            return false;
        }
        if b.get(k) == Some(&b':') {
            k += 1;
        }
        k == b.len()
    })
}

/* ===== Списки (md-editor.js:729–844) и GFM-таблицы (969–984) ===== */

/// Голова пункта списка: /^(\s*)([-*+]|\d{1,9}[.)])([ \t]+(.*))?$/
struct ItemHead {
    /// m[1]: ведущий \s* (набор ECMAScript) — в СИМВОЛАХ (набор \s — BMP,
    /// символы = UTF-16-единицам)
    indent_chars: usize,
    /// m[2]: маркер
    marker: String,
    /// пробельный прогон после маркера (в JS — m[3] без m[4], то есть [ \t]+)
    tail: String,
    /// m[4]: содержимое после пробельного прогона
    rest: Option<String>,
}

fn item_head(ex: &str) -> Option<ItemHead> {
    let mut indent_chars = 0usize;
    let mut byte_pos = 0usize;
    for c in ex.chars() {
        if crate::util::is_js_ws(c) {
            indent_chars += 1;
            byte_pos += c.len_utf8();
        } else {
            break;
        }
    }
    let b = &ex.as_bytes()[byte_pos..];
    let marker_len = match b.first() {
        Some(b'-' | b'*' | b'+') => 1,
        Some(c) if c.is_ascii_digit() => {
            let mut r = 0;
            while r < b.len() && b[r].is_ascii_digit() {
                r += 1;
            }
            if (1..=9).contains(&r) && matches!(b.get(r), Some(b'.' | b')')) {
                r + 1
            } else {
                return None;
            }
        }
        _ => return None,
    };
    let marker = ex[byte_pos..byte_pos + marker_len].to_string();
    let after = byte_pos + marker_len;
    match b.get(marker_len) {
        None => Some(ItemHead {
            indent_chars,
            marker,
            tail: String::new(),
            rest: None,
        }),
        Some(b' ' | b'\t') => {
            let mut k = marker_len;
            while matches!(b.get(k), Some(b' ' | b'\t')) {
                k += 1;
            }
            let ws_end = after + (k - marker_len);
            Some(ItemHead {
                indent_chars,
                marker,
                tail: ex[after..ws_end].to_string(),
                rest: Some(ex[ws_end..].to_string()),
            })
        }
        Some(_) => None,
    }
}

/// Срез строки с n-го символа (колонки списков считаются в символах).
fn char_slice_from(s: &str, n_chars: usize) -> String {
    s.chars().skip(n_chars).collect()
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    /// 't' — строка содержимого
    Text,
    /// 'b' — пустая строка на уровне самого пункта
    Blank,
    /// 'd' — пустая строка под открытым вложенным блоком
    Deep,
    /// 'f' — пустая строка внутри открытого забора
    Fence,
}

struct ListItem {
    content: Vec<String>,
    origin: Vec<i64>,
    kinds: Vec<Kind>,
    blank_start: bool,
    /// колонка содержимого — в СИМВОЛАХ
    col: usize,
}

fn origin_at(ctx: Option<&BlockCtx>, i: usize) -> i64 {
    match ctx {
        Some(c) => c.origin[i],
        None => -1,
    }
}

fn next_ex(tabs: &Tabs, lines: &[String], i: usize) -> Option<String> {
    lines.get(i + 1).map(|l| tabs.expand(l))
}

/// Тело пункта открывается блочным тегом: /^<(?:ul|ol|blockquote|pre|hr|table|
/// h[1-6]|p)[\s>]/ (граница тега самопорождённая — ASCII '>' или '\n').
fn starts_block_tag(body: &str) -> bool {
    let b = body.as_bytes();
    if b.first() != Some(&b'<') {
        return false;
    }
    let rest = &b[1..];
    let boundary = |s: &[u8]| -> bool {
        matches!(
            s.first(),
            Some(b'>') | Some(b' ') | Some(b'\t') | Some(b'\n') | Some(b'\r')
        )
    };
    for name in [
        &b"ul"[..],
        &b"ol"[..],
        &b"blockquote"[..],
        &b"pre"[..],
        &b"hr"[..],
        &b"table"[..],
        &b"p"[..],
    ] {
        if rest.starts_with(name) && boundary(&rest[name.len()..]) {
            return true;
        }
    }
    for lvl in b'1'..=b'6' {
        let name = [b'h', lvl];
        if rest.starts_with(&name) && boundary(&rest[name.len()..]) {
            return true;
        }
    }
    false
}

/// parseList — многоабзацные пункты, ленивое продолжение, вложенность через
/// рекурсию. Возвращает (html, следующий индекс).
#[allow(clippy::too_many_arguments)]
fn parse_list(
    tabs: &Tabs,
    lines: &[String],
    start: usize,
    refs: &mut Refs,
    depth: usize,
    collect: bool,
    ctx: Option<&BlockCtx>,
) -> (String, usize) {
    let first_ex = tabs.expand(&lines[start]);
    let Some(h) = item_head(&first_ex) else {
        // в JS сюда попасть нельзя (маркер проверен в parseBlocks)
        return (String::new(), start + 1);
    };
    let ordered = h.marker.bytes().any(|c| c.is_ascii_digit());
    let start_num: usize = if ordered {
        h.marker[..h.marker.len() - 1].parse().unwrap_or(0)
    } else {
        0
    };
    let bullet_ch = if ordered {
        String::new()
    } else {
        h.marker.clone()
    };
    // разделитель — ПОСЛЕДНИЙ байт маркера: у «10.» второй байт — цифра,
    // и сравнение по нему склеивало «10.» с «20)» и рвало 9./10./11.
    let ordered_delim = if ordered {
        h.marker.as_bytes().last().copied().unwrap_or(0)
    } else {
        0
    };
    // afterMarker = длина пробельного прогона после маркера
    // (в JS — m[3].length − m[4].length)
    let after_of = |hm: &ItemHead| -> usize { hm.tail.chars().count() };
    let mut items: Vec<ListItem> = Vec::new();
    let mut cur: Option<ListItem> = None;
    let mut loose = false;
    let mut para_open = false;
    let mut deep_block = false; // открыт вложенный блок (список/фенс)
    let mut open_fence: Option<Fence> = None;
    let mut open_math = false; // открыт многострочный блок формулы
    let mut gap_blank = false; // пустые строки идут подряд с последней непустой строки
                               // строка содержимого пункта, с которой абзац ещё не проверен на пару `$$`
    let mut scan_from = 0usize;
    let mut i = start;
    while i < lines.len() {
        let ex = tabs.expand(&lines[i]);
        if is_blank_line(&ex) {
            // пункт, начавшийся с пустой строки, выдерживает максимум одну пустую:
            // он закрывается, но последующие пункты продолжают список
            let Some(c) = cur.as_mut() else {
                break;
            };
            if c.blank_start {
                let closed = cur.take().unwrap();
                items.push(closed);
                gap_blank = true;
                para_open = false;
                i += 1;
                continue;
            }
            c.content.push(String::new());
            let origin = origin_at(ctx, i);
            let c = cur.as_mut().unwrap();
            c.origin.push(origin);
            c.kinds.push(if open_fence.is_some() || open_math {
                Kind::Fence
            } else if deep_block {
                Kind::Deep
            } else {
                Kind::Blank
            });
            gap_blank = true;
            para_open = false;
            i += 1;
            continue;
        }
        let indent = leading_spaces(&ex);
        let m = item_head(&ex);
        // содержимое текущего пункта (в т.ч. вложенные блоки глубже contentCol)
        let takes_content = match &cur {
            Some(c) => indent >= c.col,
            None => false,
        };
        if takes_content {
            let c = cur.as_mut().unwrap();
            let inner = char_slice_from(&ex, c.col);
            // одинокая `$$`, закрывающая пару абзаца пункта, — строка абзаца,
            // а не открыватель блока формулы. Вердикт — по буферу ДО этой
            // строки: сама она для `open_para` — граница абзаца
            let mut closer = false;
            if open_fence.is_none() && !open_math && fence_at(&inner).is_none() {
                closer = lone_dollars(&inner)
                    && closes_open_display(&c.content, scan_from, &inner, refs);
            }
            c.content.push(inner.clone());
            c.origin.push(origin_at(ctx, i));
            c.kinds.push(Kind::Text);
            if closer {
                scan_from = c.content.len();
            }
            if let Some(f) = &open_fence {
                if closes_fence(&inner, f) {
                    open_fence = None;
                    deep_block = false;
                }
            } else if open_math {
                // блок формулы, как и забор, закрыт своей строкой-делителем
                if math_close_line(&inner) {
                    open_math = false;
                    deep_block = false;
                }
            } else if let Some(f) = fence_at(&inner) {
                deep_block = true;
                open_fence = Some(f);
            } else {
                // однострочный блок формулы открывается и закрывается той же строкой
                open_math = matches!(math_open_at(&inner), Some(MathOpen::Multi)) && !closer;
                deep_block = if open_math {
                    true
                } else if indent > c.col {
                    deep_block
                } else {
                    is_list_marker_line(&inner)
                };
            }
            para_open = closer || para_open_after(&inner);
            gap_blank = false;
            i += 1;
            continue;
        }
        // новый пункт того же списка: маркер с отступом до 3 пробелов
        // (спека #295: пункты одного списка могут иметь разный отступ)
        let is_ord = m
            .as_ref()
            .map(|hm| hm.marker.bytes().any(|c| c.is_ascii_digit()));
        let marker_at_level = m.is_some() && indent <= 3;
        let same_type = match (&m, cur.as_ref()) {
            (Some(hm), Some(_c)) => {
                let ord_here = is_ord.unwrap_or(false);
                !(ord_here != ordered
                    || (!ord_here && hm.marker != bullet_ch)
                    || (ord_here && hm.marker.as_bytes().last() != Some(&ordered_delim)))
            }
            _ => true,
        };
        if marker_at_level && same_type {
            // строка-прерыватель на уровне списка завершает список раньше,
            // чем станет похожа на пункт
            let next = next_ex(tabs, lines, i);
            if interrupts_non_list(&ex, next.as_deref()) {
                break;
            }
            // пустые строки непосредственно перед новым пунктом делают список
            // свободным (loose) — правило линейного промежутка из спеки
            if gap_blank {
                loose = true;
            }
            // deep_block переустанавливается ниже по первому содержимому пункта
            open_fence = None;
            open_math = false;
            gap_blank = false;
            if let Some(old) = cur.take() {
                items.push(old);
            }
            let hm = m.as_ref().unwrap();
            // пункт с пустой первой строкой: отступ содержимого всегда маркер+1
            let blank_item = hm.rest.is_none() || hm.rest.as_deref() == Some("");
            let after_m = after_of(hm);
            // правило спеки: 4+ пробела после маркера — содержимое с отступом
            // маркер+1, лишние пробелы остаются частью содержимого (могут
            // начать блок кода)
            let col = if blank_item {
                hm.indent_chars + hm.marker.chars().count() + 1
            } else {
                hm.indent_chars + hm.marker.chars().count() + if after_m > 4 { 1 } else { after_m }
            };
            let first_content = char_slice_from(&ex, col);
            para_open = para_open_after(&first_content);
            let item = ListItem {
                content: vec![first_content.clone()],
                origin: vec![origin_at(ctx, i)],
                kinds: vec![Kind::Text],
                blank_start: blank_item,
                col,
            };
            if let Some(f) = fence_at(&first_content) {
                deep_block = true;
                open_fence = Some(f);
            } else if matches!(math_open_at(&first_content), Some(MathOpen::Multi)) {
                // многострочный блок формулы в первой строке пункта
                deep_block = true;
                open_math = true;
            } else {
                deep_block = is_list_marker_line(&first_content);
            }
            cur = Some(item);
            scan_from = 0;
            i += 1;
            continue;
        }
        // ленивое продолжение: строка-маркер на уровне списка ленивой быть не
        // может — она либо продолжает список, либо разрывает его (напр. «3)»
        // после «2.»)
        // в открытый дословный блок (забор, формула) ленивое продолжение
        // не заходит — иначе соседний текст вталкивался в код с меткой LAZY_MARK
        if para_open && !marker_at_level && open_fence.is_none() && !open_math {
            let next = next_ex(tabs, lines, i);
            // одинокая `$$`, закрывающая пару абзаца пункта, — его ленивая строка
            let closer = cur
                .as_ref()
                .is_some_and(|c| closes_open_display(&c.content, scan_from, &ex, refs));
            if !interrupts_paragraph(&ex, next.as_deref()) || closer {
                if let Some(c) = cur.as_mut() {
                    c.content.push(if ex.starts_with(LAZY_MARK) {
                        ex.clone()
                    } else {
                        format!("{LAZY_MARK}{ex}")
                    });
                    c.origin.push(origin_at(ctx, i));
                    c.kinds.push(Kind::Text);
                    if closer {
                        scan_from = c.content.len();
                    }
                    i += 1;
                    continue;
                }
            }
        }
        break;
    }
    if let Some(c) = cur.take() {
        items.push(c);
    }
    // пустая строка между прямыми блоками пункта — тоже loose; пустые внутри
    // фенса ('f') не считаются вовсе, пустые при открытом вложенном списке
    // ('d') — только если продолжение на уровне самого пункта (без отступа)
    'outer: for it in &items {
        for b in 0..it.content.len() {
            let kind = it.kinds[b];
            if !matches!(kind, Kind::Blank | Kind::Deep) {
                continue;
            }
            let after = it.content[b + 1..].iter().find(|x| !js_trim(x).is_empty());
            let Some(after) = after else {
                continue;
            };
            let starts_nonspace = after
                .chars()
                .next()
                .map(|c| !crate::util::is_js_ws(c))
                .unwrap_or(false);
            if kind == Kind::Blank || starts_nonspace {
                loose = true;
                break 'outer;
            }
        }
    }
    let mut inner_parts: Vec<String> = Vec::new();
    for it in &mut items {
        // хвостовые пустые строки пункта не рендерятся
        while it
            .content
            .last()
            .map(|l| js_trim(l).is_empty())
            .unwrap_or(false)
        {
            it.content.pop();
            it.origin.pop();
        }
        let item_ctx = ctx.map(|c| BlockCtx {
            origin: &it.origin,
            mask: c.mask,
        });
        // определения ссылок внутри пунктов собираются в pass 1 рекурсивно,
        // как в цитатах: определение из списка должно выигрывать у более
        // позднего верхнеуровневого, а не быть невидимым первому проходу
        let body = parse_blocks(
            tabs,
            &it.content,
            BlockOpts {
                refs,
                tight: !loose,
                depth: depth + 1,
                collect,
                ctx: item_ctx,
            },
        );
        // содержимое-блок (а не tight-абзац) печатается с новой строки после <li>
        let block_first = starts_block_tag(&body);
        let open_li = if (loose || block_first) && !body.is_empty() {
            "<li>\n"
        } else {
            "<li>"
        };
        inner_parts.push(format!("{open_li}{body}</li>"));
    }
    let inner = inner_parts.join("\n");
    let tag = if ordered { "ol" } else { "ul" };
    let start_attr = if ordered && start_num != 1 {
        format!(" start=\"{start_num}\"")
    } else {
        String::new()
    };
    let html = format!("<{tag}{start_attr}>\n{inner}\n</{tag}>\n");
    (html, i)
}

pub fn parse_blocks(tabs: &Tabs, lines: &[String], opts: BlockOpts) -> String {
    let mut frags: Vec<String> = Vec::new();
    let mut i = 0usize;
    while i < lines.len() {
        let line = tabs.expand(&lines[i]);
        if is_blank_line(&line) {
            i += 1;
            continue;
        }

        /* --- забор кода --- */
        if let Some(f) = fence_at(&line) {
            let fence_indent = leading_spaces(&line);
            let open_idx = i;
            let mut buf: Vec<&String> = Vec::new();
            i += 1;
            while i < lines.len() && !closes_fence(&tabs.expand(&lines[i]), &f) {
                buf.push(&lines[i]);
                i += 1;
            }
            let unclosed = i >= lines.len();
            if unclosed {
                // у незакрытого фенса хвостовые пустые строки не входят:
                // ни в содержимое, ни в точку вставки закрывателя
                while buf.last().map(|l| js_trim(l).is_empty()).unwrap_or(false) {
                    buf.pop();
                }
            }
            let content_end = open_idx + 1 + buf.len();
            if i < lines.len() {
                i += 1;
            }
            mark_fenced(
                opts.ctx.as_ref(),
                open_idx,
                i,
                unclosed,
                open_idx,
                content_end,
                Some((f.ch, f.len)),
            );
            if opts.collect {
                continue;
            }
            let joined = verbatim_content(tabs, &buf, fence_indent);
            // info-строка: экранирования/entities снимаются, берётся первое слово
            let info = unescape_string(trim_end_sp(&f.info));
            let lang = info.split([' ', '\t']).next().unwrap_or("");
            let cls = if info.is_empty() {
                String::new()
            } else {
                format!(" class=\"language-{}\"", esc(lang))
            };
            frags.push(format!("<pre><code{}>{}</code></pre>\n", cls, esc(&joined)));
            continue;
        }

        /* --- блок формулы: $$ отдельной строкой или $$…$$ одной строкой --- */
        if let Some(m) = math_open_at(&line) {
            let open_idx = i;
            let mut buf: Vec<&String> = Vec::new();
            // block_end — строка сразу за блоком: за закрывающей у закрытого,
            // за последней содержательной строкой у незакрытого (хвостовые
            // пустые строки поглощены, но закрывающая автофикса идёт до них)
            let (content, block_end, closed) = match m {
                // однострочный блок несёт тот же завершающий \n, что многострочный
                MathOpen::OneLine(content) => {
                    i += 1;
                    let content = if content.is_empty() {
                        String::new()
                    } else {
                        format!("{content}\n")
                    };
                    (content, i, true)
                }
                MathOpen::Multi => {
                    let indent = leading_spaces(&line);
                    i += 1;
                    while i < lines.len() && !math_close_line(&tabs.expand(&lines[i])) {
                        buf.push(&lines[i]);
                        i += 1;
                    }
                    let closed = i < lines.len();
                    if closed {
                        i += 1;
                    } else {
                        while buf.last().map(|l| js_trim(l).is_empty()).unwrap_or(false) {
                            buf.pop();
                        }
                    }
                    let block_end = if closed { i } else { open_idx + 1 + buf.len() };
                    (verbatim_content(tabs, &buf, indent), block_end, closed)
                }
            };
            mark_math(opts.ctx.as_ref(), open_idx, i, block_end, closed, open_idx);
            if opts.collect {
                continue;
            }
            // та же роль в HTML, что у забора ```math
            frags.push(format!(
                "<pre><code class=\"language-math\">{}</code></pre>\n",
                esc(&content)
            ));
            continue;
        }

        /* --- блок кода с отступом (4+ пробела после раскрытия табов) --- */
        if line.as_bytes().starts_with(b"    ") {
            let code_start = i;
            let mut buf: Vec<String> = Vec::new();
            while i < lines.len() {
                let ex = tabs.expand(&lines[i]);
                if ex.as_bytes().starts_with(b"    ") {
                    buf.push(ex[4..].to_string());
                    i += 1;
                    continue;
                }
                if js_trim(&ex).is_empty() {
                    buf.push(String::new());
                    i += 1;
                    continue;
                }
                break;
            }
            mark_fenced(opts.ctx.as_ref(), code_start, i, false, usize::MAX, i, None);
            while buf.last().map(|l| js_trim(l).is_empty()).unwrap_or(false) {
                buf.pop();
            }
            let joined = format!(
                "{}{}",
                buf.join("\n"),
                if buf.is_empty() { "" } else { "\n" }
            );
            frags.push(format!("<pre><code>{}</code></pre>\n", esc(&joined)));
            continue;
        }

        /* --- ATX-заголовок --- */
        // закрывающая серия # — только через пробел, иначе решётки остаются содержимым
        let atx = match match_atx_empty(&line) {
            Some(hashes) => Some((hashes, String::new())),
            None => match_atx_content(&line)
                .map(|(hashes, content)| (hashes, trim_end_sp(content).to_string())),
        };
        if let Some((hashes, content)) = atx {
            let lvl = hashes - leading_spaces(&line);
            frags.push(format!(
                "<h{lvl}>{}</h{lvl}>\n",
                render_inline_in(&content, &opts, i)
            ));
            i += 1;
            continue;
        }

        /* --- тематический разрыв --- */
        if is_thematic(&line) {
            frags.push("<hr />\n".to_string());
            i += 1;
            continue;
        }

        /* --- цитата (с ленивым продолжением абзаца) --- */
        if opts.depth < 50 && is_quote_line(&line) {
            let mut buf: Vec<String> = Vec::new();
            let mut buf_origin: Vec<i64> = Vec::new();
            let mut para_open = false;
            // открытый дословный блок: ленивое продолжение абзаца в него
            // не заходит — иначе соседний текст вталкивался в код/формулу
            // вместе с меткой LAZY_MARK (NUL в теле кода)
            let mut open_fence: Option<Fence> = None;
            let mut open_math = false;
            // строка buf, с которой абзац цитаты ещё не проверен на пару `$$`
            let mut scan_from = 0usize;
            while i < lines.len() {
                let ex = tabs.expand(&lines[i]);
                if is_quote_line(&ex) {
                    let inner = strip_quote_prefix(&ex).unwrap_or(&ex);
                    // одинокая `$$`, закрывающая пару абзаца цитаты, — его
                    // строка: абзац открыт и после неё
                    let closer = closes_open_display(&buf, scan_from, inner, opts.refs);
                    buf.push(inner.to_string());
                    if let Some(ctx) = &opts.ctx {
                        buf_origin.push(ctx.origin[i]);
                    }
                    if closer || js_trim(inner).is_empty() {
                        scan_from = buf.len();
                    }
                    // границы дословных блоков: открыватель и закрыватель,
                    // как их видит вложенный разбор
                    if let Some(f) = &open_fence {
                        if closes_fence(inner, f) {
                            open_fence = None;
                        }
                    } else if open_math {
                        if math_close_line(inner) {
                            open_math = false;
                        }
                    } else if let Some(f) = fence_at(inner) {
                        open_fence = Some(f);
                    } else if matches!(math_open_at(inner), Some(MathOpen::Multi)) && !closer {
                        // как и в списке: одинокая `$$`, закрывшая пару абзаца,
                        // открывателем блока формулы не становится
                        open_math = true;
                    }
                    para_open = closer || para_open_after(inner);
                    i += 1;
                    continue;
                }
                let next = lines.get(i + 1).map(|l| tabs.expand(l));
                // леничная строка `$$` тоже может оказаться закрывающей;
                // в открытый дословный блок ленивое продолжение не заходит
                if !js_trim(&ex).is_empty()
                    && para_open
                    && open_fence.is_none()
                    && !open_math
                    && (!interrupts_paragraph(&ex, next.as_deref())
                        || closes_open_display(&buf, scan_from, &ex, opts.refs))
                {
                    let closer = lone_dollars(&ex);
                    buf.push(if ex.starts_with(LAZY_MARK) {
                        ex
                    } else {
                        format!("{LAZY_MARK}{ex}")
                    });
                    if let Some(ctx) = &opts.ctx {
                        buf_origin.push(ctx.origin[i]);
                    }
                    if closer {
                        scan_from = buf.len();
                    }
                    i += 1;
                    continue;
                }
                break;
            }
            // в режиме сбора цитата разбирается (определения внутри регистрируются
            // глобально), но не рендерится
            let quote_ctx = opts.ctx.as_ref().map(|ctx| BlockCtx {
                origin: &buf_origin,
                mask: ctx.mask,
            });
            let inner_html = parse_blocks(
                tabs,
                &buf,
                BlockOpts {
                    refs: opts.refs,
                    tight: false,
                    depth: opts.depth + 1,
                    collect: opts.collect,
                    ctx: quote_ctx,
                },
            );
            if !opts.collect {
                frags.push(format!("<blockquote>\n{inner_html}</blockquote>\n"));
            }
            continue;
        }

        /* --- GFM-таблица: заголовок содержит |, разделитель совпадает по числу ячеек --- */
        if line.contains('|') && i + 1 < lines.len() && is_table_sep(&tabs.expand(&lines[i + 1])) {
            let head = split_cells(&line);
            let sep_cells = split_cells(&tabs.expand(&lines[i + 1]));
            if head.len() == sep_cells.len() {
                let aligns: Vec<Option<&'static str>> = sep_cells
                    .iter()
                    .map(|c| {
                        if c.starts_with(':') && c.ends_with(':') {
                            Some("center")
                        } else if c.ends_with(':') {
                            Some("right")
                        } else if c.starts_with(':') {
                            Some("left")
                        } else {
                            None
                        }
                    })
                    .collect();
                let head_idx = i;
                i += 2;
                // строка таблицы — вместе с её номером: инлайн-разбор ячейки
                // отчётывает непарные `$` в строку документа
                let mut rows: Vec<(usize, Vec<String>)> = Vec::new();
                // строка без `|` — тоже строка таблицы (одна ячейка): она
                // дополняется пустыми до числа колонок. Таблицу рвут пустая
                // строка и начало другого блока, как в спеке GFM
                while i < lines.len() && !stops_table(&tabs.expand(&lines[i])) {
                    rows.push((i, split_cells(&tabs.expand(&lines[i]))));
                    i += 1;
                }
                let mut table = String::from("<table><thead><tr>");
                for (ci, c) in head.iter().enumerate() {
                    let a = aligns.get(ci).copied().flatten();
                    table.push_str(&format!(
                        "<th{}>{}</th>",
                        a.map(|a| format!(" align=\"{a}\"")).unwrap_or_default(),
                        render_inline_in(c, &opts, head_idx)
                    ));
                }
                table.push_str("</tr></thead><tbody>");
                for (row_idx, r) in &rows {
                    table.push_str("<tr>");
                    for (ci, _) in head.iter().enumerate() {
                        let a = aligns.get(ci).copied().flatten();
                        let cell = r.get(ci).map(String::as_str).unwrap_or("");
                        table.push_str(&format!(
                            "<td{}>{}</td>",
                            a.map(|a| format!(" align=\"{a}\"")).unwrap_or_default(),
                            render_inline_in(cell, &opts, *row_idx)
                        ));
                    }
                    table.push_str("</tr>");
                }
                table.push_str("</tbody></table>\n");
                frags.push(table);
                continue;
            }
        }

        /* --- список (многоабзацные пункты, ленивое продолжение, вложенность) --- */
        if opts.depth < 50 && is_list_marker_line(&line) {
            let ctx_ref = opts.ctx.as_ref();
            let (html, next) =
                parse_list(tabs, lines, i, opts.refs, opts.depth, opts.collect, ctx_ref);
            frags.push(html);
            i = next;
            continue;
        }

        /* --- абзац (+ setext-заголовок) --- */
        let para_start = i;
        let mut buf: Vec<String> = Vec::new();
        let mut setext_line: isize = -1;
        let mut setext = 0u8;
        // строка buf, с которой абзац ещё не проверен на открытую пару `$$`
        let mut scan_from = 0usize;
        while i < lines.len() {
            let l = tabs.expand(&lines[i]);
            if is_blank_line(&l) {
                break;
            }
            let lazy = l.starts_with(LAZY_MARK);
            // ленивая строка — только текст: не подчёркивание и не прерыватель
            if !buf.is_empty() && !lazy && is_setext_underline(&l).is_some() {
                setext = if js_trim(&l).starts_with('=') { 1 } else { 2 };
                setext_line = i as isize;
                break;
            }
            if !buf.is_empty() && !lazy {
                let next = lines.get(i + 1).map(|l| tabs.expand(l));
                if interrupts_paragraph(&l, next.as_deref()) {
                    // одинокая `$$`, закрывающая пару, открытую строками
                    // абзаца выше, — его строка, а не открыватель нового блока
                    if !closes_open_display(&buf, scan_from, &l, opts.refs) {
                        // открытый `$$…`/`\[…`: обычный прерыватель между
                        // открывателем и закрывающей не рвёт блок, если пара
                        // подтверждается дальше (до пустой строки) —
                        // потребляется весь блок. Самостоятельные же блоки —
                        // забор, голая `$$`, однострочная `$$x$$` — рвут
                        // абзац как раньше
                        if fence_at(&l).is_none()
                            && math_open_at(&l).is_none()
                            && !math_close_line(&l)
                        {
                            if let Some(end) =
                                display_pair_end(&buf, scan_from, i, lines, tabs, opts.refs)
                            {
                                for line in &lines[i..=end] {
                                    let lk = tabs.expand(line);
                                    buf.push(para_line(&lk).to_string());
                                }
                                scan_from = buf.len();
                                i = end + 1;
                                continue;
                            }
                        }
                        break;
                    }
                    buf.push(para_line(&l).to_string());
                    scan_from = buf.len();
                    i += 1;
                    continue;
                }
            }
            // ведущие пробелы строк-продолжений — блочный отступ, в текст не попадают
            buf.push(para_line(&l).to_string());
            i += 1;
        }
        // Страховка от зацикливания: строка, которую не взял ни один блок,
        // отдаётся как обычный текст — главный цикл обязан сдвигаться всегда.
        if buf.is_empty() {
            buf.push(line.clone());
            i += 1;
        }
        if opts.collect {
            peel_link_defs(&buf, opts.refs);
            if setext_line != -1 {
                i = setext_line as usize + 1;
            }
            continue;
        }
        let eaten = peel_link_defs(&buf, opts.refs);
        let rest = &buf[eaten..];
        // строки абзаца в документе — с учётом съеденных определений ссылок
        let first = para_start + eaten;
        if setext_line != -1 && rest.is_empty() {
            // абзац состоял только из определений — подчёркивание остаётся текстом
            i = setext_line as usize;
            continue;
        }
        if rest.is_empty() {
            // абзац целиком состоит из определений ссылок
            continue;
        }
        if setext_line != -1 {
            // хвост trimается у ОБЪЕДИНЁННОГО заголовка: подрезка каждой
            // строки стирала «a  \n» — жёсткий перенос терялся
            let joined = trim_end_sp(&rest.join("\n")).to_string();
            frags.push(format!(
                "<h{setext}>{}</h{setext}>\n",
                render_inline_in(&joined, &opts, first)
            ));
            i = setext_line as usize + 1;
        } else {
            frags.push(render_paragraph(rest, &opts, first));
        }
    }
    // фрагменты склеиваются: блоки уже несут свой \n, tight-абзац — нет
    let mut out = String::new();
    for fr in &frags {
        if !out.is_empty() && !out.ends_with('\n') && !fr.is_empty() {
            out.push('\n');
        }
        out.push_str(fr);
    }
    out
}

/// Маска «строки внутри забора» для линтера (md-editor.js:869–876, 904–909).
/// `unclosed_open` — индекс открывателя для списка незакрытых (usize::MAX — нет);
/// `content_end` — строка контейнера сразу за содержимым незакрытого блока,
/// `fence` — знак и длина ограждения (`None` у блока с отступом, он не бывает
/// незакрытым). Незакрытый блок помнится целиком: где открыт, где кончился
/// контейнер и чем закрываться — автофиксу больше нечем это угадывать.
fn mark_fenced(
    ctx: Option<&BlockCtx>,
    from: usize,
    to: usize,
    unclosed: bool,
    unclosed_open: usize,
    content_end: usize,
    fence: Option<(u8, usize)>,
) {
    let Some(ctx) = ctx else { return };
    let Some(mask) = ctx.mask else { return };
    let mut m = mask.borrow_mut();
    for k in from..to {
        let o = ctx.origin[k];
        if o >= 0 {
            m.fenced[o as usize] = true;
        }
    }
    if unclosed {
        // строки ДОКУМЕНТА, как у блоков формул: внутри пункта списка индекс
        // строки пункта на строку документа не похож
        let Some((ch, len)) = fence else { return };
        let open = match ctx.origin.get(unclosed_open) {
            Some(&at) if at >= 0 => at as usize,
            _ => return,
        };
        let end = match ctx.origin.get(content_end) {
            Some(&next) if next >= 0 => next as usize,
            _ => match ctx.origin.get(content_end - 1) {
                Some(&last) if last >= 0 => last as usize + 1,
                _ => return,
            },
        };
        m.unclosed.push(UnclosedFence { open, end, ch, len });
    }
}

/// Маска «строки внутри блока формулы» — та же дословная зона, что и забор:
/// строки `from..to`. Незакрытый блок (`closed == false`) помнится парой
/// абсолютных строк (открыватель, `block_end`): по ней линтер указывает
/// строку открытия, а автофикс ставит закрывающую. Контейнер кончился вместе
/// с блоком — закрывающая идёт сразу за его последней строкой.
fn mark_math(
    ctx: Option<&BlockCtx>,
    from: usize,
    to: usize,
    block_end: usize,
    closed: bool,
    open: usize,
) {
    let Some(ctx) = ctx else { return };
    let Some(mask) = ctx.mask else { return };
    let mut m = mask.borrow_mut();
    for k in from..to {
        let o = ctx.origin[k];
        if o >= 0 {
            m.math[o as usize] = true;
        }
    }
    if closed {
        return;
    }
    let after = match ctx.origin.get(block_end) {
        Some(&next) => next,
        None => ctx.origin[block_end - 1] + 1,
    };
    m.unclosed_math
        .push((ctx.origin[open] as usize, after as usize));
}

/// Канал линтера для текста блока, строки которого идут в документе с `first`
/// (или `None`, если маски нет).
fn inline_lint<'a>(raw: &'a str, opts: &'a BlockOpts, first: usize) -> Option<DollarLint<'a>> {
    let ctx = opts.ctx.as_ref()?;
    let mask = ctx.mask?;
    let n = raw.matches('\n').count() + 1;
    let end = (first + n).min(ctx.origin.len());
    let origin = &ctx.origin[first.min(end)..end];
    Some(DollarLint::new(raw, origin, mask))
}

/// Инлайн-разбор текста блока, строки которого идут в документе с `first`:
/// непарные `$` попадают в маску линтера, если она есть.
fn render_inline_in(raw: &str, opts: &BlockOpts, first: usize) -> String {
    render_inline_tracked(raw, opts.refs, inline_lint(raw, opts, first))
}

/// renderParagraph (md-editor.js:496–503): весь абзац — один инлайн-проход,
/// акценты и жёсткие переносы работают через границы строк. `first` — первая
/// строка абзаца в документе.
///
/// Выключная пара на нескольких строках исходника — блок: текст до неё и
/// после — свои абзацы, как если бы автор поставил пустые строки. Одна
/// инлайн-проходка (`inline_lint`) покрывает все части: строки формулы
/// попадают в маску линтера, как и раньше.
fn render_paragraph(lines: &[String], opts: &BlockOpts, first: usize) -> String {
    let mut body = lines.join("\n");
    body = trim_end_sp(&body).to_string();
    let parts = render_para_parts(&body, opts.refs, inline_lint(&body, opts, first));
    if parts.is_empty() {
        return if opts.tight {
            String::new()
        } else {
            "<p></p>\n".to_string()
        };
    }
    let para = |s: &str| {
        if opts.tight {
            s.to_string()
        } else {
            format!("<p>{s}</p>\n")
        }
    };
    let mut out = String::new();
    for part in parts {
        let fr = match part {
            ParaPart::Text(s) => para(&s),
            // та же роль в HTML, что у блока `$$` и забора ```math
            ParaPart::Display(content) => format!(
                "<pre><code class=\"language-math\">{}</code></pre>\n",
                esc(&format!("{content}\n"))
            ),
        };
        if !out.is_empty() && !out.ends_with('\n') {
            out.push('\n');
        }
        out.push_str(&fr);
    }
    out
}

#[cfg(test)]
mod tests {
    fn p(text: &str) -> String {
        crate::parser::parse_markdown(text)
    }

    #[test]
    fn paragraphs_and_escapes() {
        assert_eq!(p("hello"), "<p>hello</p>\n");
        assert_eq!(p("a\nb"), "<p>a\nb</p>\n");
        assert_eq!(p("a\n\nb"), "<p>a</p>\n<p>b</p>\n");
        assert_eq!(p("<x>"), "<p>&lt;x&gt;</p>\n");
    }

    #[test]
    fn atx_setext_hr() {
        assert_eq!(p("# Заголовок"), "<h1>Заголовок</h1>\n");
        assert_eq!(p("## ### "), "<h2></h2>\n");
        assert_eq!(p("## foo #"), "<h2>foo</h2>\n");
        assert_eq!(p("Title\n=====\n"), "<h1>Title</h1>\n");
        assert_eq!(p("Title\n-----\n"), "<h2>Title</h2>\n");
        assert_eq!(p("---\n"), "<hr />\n");
        assert_eq!(p("* * *\n"), "<hr />\n");
        assert_eq!(p("_ _ _\n"), "<hr />\n");
    }

    #[test]
    fn fenced_and_indented_code() {
        assert_eq!(
            p("```js\nvar x = \"<b>\";\n```"),
            "<pre><code class=\"language-js\">var x = &quot;&lt;b&gt;&quot;;\n</code></pre>\n"
        );
        assert_eq!(p("~~~\n<a>\n~~~"), "<pre><code>&lt;a&gt;\n</code></pre>\n");
        assert_eq!(p("```\nunclosed"), "<pre><code>unclosed\n</code></pre>\n");
        assert_eq!(
            p("    code\n    line"),
            "<pre><code>code\nline\n</code></pre>\n"
        );
        assert_eq!(
            p("    a\n\n    b"),
            "<pre><code>a\n\nb\n</code></pre>\n",
            "пустая строка между кодом сохраняется"
        );
    }

    #[test]
    fn fence_dedent() {
        assert_eq!(
            p("  ```\n  hi\n  ```"),
            "<pre><code>hi\n</code></pre>\n",
            "содержимое теряет отступ до уровня забора"
        );
    }

    #[test]
    fn blockquotes() {
        assert_eq!(p("> quote"), "<blockquote>\n<p>quote</p>\n</blockquote>\n");
        assert_eq!(
            p("> a\n>\n> b"),
            "<blockquote>\n<p>a</p>\n<p>b</p>\n</blockquote>\n"
        );
        assert_eq!(
            p("> # Head"),
            "<blockquote>\n<h1>Head</h1>\n</blockquote>\n"
        );
        assert_eq!(
            p("> a\nlazy"),
            "<blockquote>\n<p>a\nlazy</p>\n</blockquote>\n",
            "ленивое продолжение абзаца"
        );
    }

    /// `\` перед не-ASCII — литеральный слеш: срез по байтам резал символ и
    /// паниковал (`[a]: /u\ж` роняло все режимы, включая --tui).
    #[test]
    fn escaped_multibyte_in_link_defs() {
        assert_eq!(
            p("[a]: /u\\ж\n\n[a]"),
            "<p><a href=\"/u%5C%D0%B6\">a</a></p>\n"
        );
        assert_eq!(
            p("[a]: /u \"t\\ж\"\n\n[a]"),
            "<p><a href=\"/u\" title=\"t\\ж\">a</a></p>\n"
        );
    }

    #[test]
    fn link_definitions() {
        assert_eq!(p("[a]: /url"), "");
        assert_eq!(
            p("[a]: /url\n\n[text][a]"),
            "<p><a href=\"/url\">text</a></p>\n",
            "определение из pass 1 разрешается в pass 2"
        );
    }

    /// Блок формулы в HTML — код-блок с языком math.
    fn math_block(content: &str) -> String {
        format!("<pre><code class=\"language-math\">{content}</code></pre>\n")
    }

    /// Инлайн-формула в HTML.
    fn math_inline(text: &str) -> String {
        format!("<code class=\"language-math\">{text}</code>")
    }

    #[test]
    fn math_blocks() {
        assert_eq!(p("$$\nx\n$$"), math_block("x\n"));
        // однострочная форма: содержимое между парами, обрезанное по краям
        assert_eq!(p("$$x$$"), math_block("x\n"));
        assert_eq!(p("$$  x  $$"), math_block("x\n"));
        // отступ до 3 пробелов; содержимое теряет отступ до уровня открывателя
        assert_eq!(
            p("  $$\n  a\n   b\n  $$"),
            math_block("a\n b\n"),
            "содержимое теряет отступ до уровня открывателя"
        );
        // закрывающая — строка из одних `$$` (до 3 пробелов и пробельный хвост)
        assert_eq!(p("$$\nx $$\n  $$  \n"), math_block("x $$\n"));
        // 4 пробела — блок кода, а не формула; и закрывающей такая строка не быть
        assert_eq!(p("    $$\n    x"), "<pre><code>$$\nx\n</code></pre>\n");
        assert_eq!(p("$$\nx\n    $$\n"), math_block("x\n    $$\n"));
        // незакрытый — до конца контейнера, хвостовые пустые строки не входят
        assert_eq!(p("$$\nx\n\n\n"), math_block("x\n"));
        // пустые строки внутри закрытого блока сохраняются
        assert_eq!(p("$$\na\n\nb\n$$"), math_block("a\n\nb\n"));
        // пустой блок
        assert_eq!(p("$$\n$$"), math_block(""));
        // прерывает абзац, как забор
        assert_eq!(
            p("a\n$$x$$\nb"),
            format!("<p>a</p>\n{}<p>b</p>\n", math_block("x\n"))
        );
        // содержимое дословно: решётки, акценты, ссылки, кавычки и `$` не разбираются
        assert_eq!(
            p("$$\n#нет *a* [x](y) `$` \\$ $$x$$\n$$"),
            math_block("#нет *a* [x](y) `$` \\$ $$x$$\n")
        );
    }

    #[test]
    fn bracket_math_blocks() {
        // \[…\] — блок, как $$…$$: отдельной строкой, одной строкой, с пробелами
        assert_eq!(p("\\[\nx\n\\]"), math_block("x\n"));
        assert_eq!(p("\\[x\\]"), math_block("x\n"));
        assert_eq!(p("\\[  x  \\]"), math_block("x\n"));
        // пустые строки внутри, незакрытый — до конца документа
        assert_eq!(p("\\[\na\n\nb\n\\]"), math_block("a\n\nb\n"));
        assert_eq!(p("\\[\nx\n\n\n"), math_block("x\n"));
        // блок, открытый `\[`, закрывается первой подошедшей парой
        assert_eq!(p("\\[\nx\n$$"), math_block("x\n"));
        assert_eq!(p("$$\nx\n\\]"), math_block("x\n"));
        // прерывает абзац, как забор
        assert_eq!(
            p("a\n\\[x\\]\nb"),
            format!("<p>a</p>\n{}<p>b</p>\n", math_block("x\n"))
        );
        // содержимое дословно: `$`, скобки и разметка не разбираются
        assert_eq!(
            p("\\[\n#нет *a* $x$ \\(y\\) `z`\n\\]"),
            math_block("#нет *a* $x$ \\(y\\) `z`\n")
        );
        // блоком не становится: пустые скобки, экранированный слеш
        assert_eq!(p("\\[ \\]"), "<p>[ ]</p>\n");
        assert_eq!(p("\\[\\]"), "<p>[]</p>\n");
        assert_eq!(p("\\[\\\\\\]"), "<p>[\\]</p>\n");
        // нет закрывающей на строке — prose, а не блок до конца документа
        assert_eq!(p("\\[x = 1"), "<p>[x = 1</p>\n");
        // текст после закрывающей: ссылка — литеральные скобки, прочее —
        // абзац с инлайн-формулой посередине
        assert_eq!(p("\\[x\\](y)"), "<p>[x](y)</p>\n");
        assert_eq!(p("\\[not a link](/foo)"), "<p>[not a link](/foo)</p>\n");
        assert_eq!(
            p("a \\[x\\] и \\[y\\] b"),
            format!(
                "<p>a {} и {} b</p>\n",
                math_inline("\\[x\\]"),
                math_inline("\\[y\\]")
            )
        );
    }

    #[test]
    fn bracket_math_blocks_in_containers() {
        assert_eq!(
            p("> \\[\n> x\n> \\]"),
            format!("<blockquote>\n{}</blockquote>\n", math_block("x\n"))
        );
        // ленивая строка не продолжает открытый блок формулы в цитате
        assert_eq!(
            p("> \\[\nx"),
            format!("<blockquote>\n{}</blockquote>\n<p>x</p>\n", math_block(""))
        );
        assert_eq!(
            p("- \\[\n  x\n  \\]"),
            format!("<ul>\n<li>\n{}</li>\n</ul>\n", math_block("x\n"))
        );
        // однострочный блок в первой строке пункта
        assert_eq!(
            p("- \\[x\\]\n- b"),
            format!(
                "<ul>\n<li>\n{}</li>\n<li>b</li>\n</ul>\n",
                math_block("x\n")
            )
        );
        // пустая строка внутри блока формулы не делает список loose
        assert_eq!(
            p("- \\[\n  a\n\n  b\n  \\]\n- c"),
            format!(
                "<ul>\n<li>\n{}</li>\n<li>c</li>\n</ul>\n",
                math_block("a\n\nb\n")
            )
        );
    }

    #[test]
    fn math_blocks_in_containers() {
        assert_eq!(
            p("> $$\n> x\n> $$"),
            format!("<blockquote>\n{}</blockquote>\n", math_block("x\n"))
        );
        // ленивая строка не продолжает открытый блок формулы в цитате
        assert_eq!(
            p("> $$\nx"),
            format!("<blockquote>\n{}</blockquote>\n<p>x</p>\n", math_block(""))
        );
        assert_eq!(
            p("- $$\n  x\n  $$"),
            format!("<ul>\n<li>\n{}</li>\n</ul>\n", math_block("x\n"))
        );
        // однострочный блок в первой строке пункта
        assert_eq!(
            p("- $$x$$\n- b"),
            format!(
                "<ul>\n<li>\n{}</li>\n<li>b</li>\n</ul>\n",
                math_block("x\n")
            )
        );
        // пустая строка внутри блока формулы не делает список loose — как у забора
        assert_eq!(
            p("- $$\n  a\n\n  b\n  $$\n- c"),
            format!(
                "<ul>\n<li>\n{}</li>\n<li>c</li>\n</ul>\n",
                math_block("a\n\nb\n")
            )
        );
        // блок в пункте кончился вместе с пунктом: следующий пункт — на месте
        assert_eq!(
            p("- $$\n  x\n- c"),
            format!(
                "<ul>\n<li>\n{}</li>\n<li>c</li>\n</ul>\n",
                math_block("x\n")
            )
        );
    }

    #[test]
    fn math_inline_in_blocks() {
        assert_eq!(
            p("# Формула $x^2$"),
            format!("<h1>Формула {}</h1>\n", math_inline("$x^2$"))
        );
        assert_eq!(
            p("Заголовок $x$\n==="),
            format!("<h1>Заголовок {}</h1>\n", math_inline("$x$"))
        );
        assert_eq!(
            p("| $a$ | b |\n|---|---|\n| $c$ | d |"),
            format!(
                "<table><thead><tr><th>{}</th><th>b</th></tr></thead>\
                 <tbody><tr><td>{}</td><td>d</td></tr></tbody></table>\n",
                math_inline("$a$"),
                math_inline("$c$")
            )
        );
        // `$$` с текстом, не закрытый на строке, — обычный текст, а не блок:
        // иначе строка прозы, начатая с `$$`, глотала бы всё до конца документа
        assert_eq!(p("$$x$$ y"), format!("<p>{} y</p>\n", math_inline("$$x$$")));
        assert_eq!(p("$$x = 1"), "<p>$$x = 1</p>\n");
        // пустая строка до одинокой `$$` — пары нет: абзац с непарным `$$`,
        // а за ним — незакрытый блок (как без пустой строки было в 0.7.0)
        assert_eq!(
            p("$$x = 1\n\n$$"),
            format!("<p>$$x = 1</p>\n{}", math_block(""))
        );
        // закрывающая пара — первая: две формулы на строке — абзац, а не блок
        assert_eq!(
            p("$$a$$ и $$b$$"),
            format!(
                "<p>{} и {}</p>\n",
                math_inline("$$a$$"),
                math_inline("$$b$$")
            )
        );
        // после первой пары есть текст — не блок, даже если в конце ещё пара
        assert_eq!(
            p("$$x$$ y $$"),
            format!("<p>{} y $$</p>\n", math_inline("$$x$$"))
        );
        // три доллара подряд — не пары: текст остаётся текстом
        assert_eq!(p("$$$a$$$"), "<p>$$$a$$$</p>\n");
        // экранированный `$` в содержимом — не закрывающая пара: слеш съедает
        // первый из трёх долларов, закрывающая — последние два
        assert_eq!(p("$$a\\$$$"), math_block("a\\$\n"));
        // в коде формулы не ищутся
        assert_eq!(p("`$x$`\n"), "<p><code>$x$</code></p>\n");
        assert_eq!(p("```\n$$x$$\n```\n"), "<pre><code>$$x$$\n</code></pre>\n");
    }

    /// Выключная пара, пересёкшая строки абзаца, — блок, и абзац рвётся
    /// вокруг неё; `$$` и `\[…\]` одинаково на всех контекстах: блок из
    /// открывателя отдельной строкой, пара в абзаце, одна строка с текстом,
    /// незакрытая.
    #[test]
    fn display_pair_across_lines_is_a_block() {
        // открыватель отдельной строкой — как в 0.7.0
        assert_eq!(p("$$\nx = 1\n$$"), math_block("x = 1\n"));
        assert_eq!(p("\\[\nx = 1\n\\]"), math_block("x = 1\n"));
        // формула на строке открывателя, закрывающая — на следующей: одинокая
        // `$$` закрывает пару абзаца, а не открывает новый блок
        assert_eq!(p("$$x = 1\n$$"), math_block("x = 1\n"));
        assert_eq!(p("\\[x = 1\n\\]"), math_block("x = 1\n"));
        // закрывающая после текста, формула в несколько строк
        assert_eq!(p("$$ x\n y $$"), math_block("x\ny\n"));
        assert_eq!(p("\\[ x\n y \\]"), math_block("x\ny\n"));
        // внутри абзаца: текст до и после — свои абзацы
        let split = format!("<p>До.</p>\n{}<p>После.</p>\n", math_block("x\ny\n"));
        assert_eq!(p("До.\n$$ x\n y $$\nПосле."), split);
        assert_eq!(p("До.\n\\[ x\n y \\]\nПосле."), split);
        let mid = format!("<p>До</p>\n{}<p>после</p>\n", math_block("x\ny\n"));
        assert_eq!(p("До $$ x\n y $$ после"), mid);
        // две пары подряд: пробел между ними — не абзац
        assert_eq!(
            p("$$a\n$$ $$b\n$$"),
            format!("{}{}", math_block("a\n"), math_block("b\n"))
        );
        // акцент не переносится через разрыв
        assert_eq!(
            p("*a $$x\n$$ b*"),
            format!("<p>*a</p>\n{}<p>b*</p>\n", math_block("x\n"))
        );
        // код-спан через строки прячет `$$`: пары нет, абзац цел
        assert_eq!(
            p("a `b\n$$x = 1\n$$\nc`"),
            "<p>a <code>b $$x = 1 $$ c</code></p>\n"
        );
        // одна строка — по-прежнему абзац с инлайн-формулами
        let pair = format!(
            "<p>{} текст {}</p>\n",
            math_inline("$$x$$"),
            math_inline("$$y$$")
        );
        assert_eq!(p("$$x$$ текст $$y$$"), pair);
        assert_eq!(
            p("$$ x $$ текст"),
            format!("<p>{} текст</p>\n", math_inline("$$ x $$"))
        );
        // незакрытые — как в 0.7.0: открыватель без пары в абзаце — текст,
        // а одинокая `$$` без открытой пары — блок без закрывающей
        assert_eq!(
            p("цена $$\n$$"),
            format!("<p>цена $$</p>\n{}", math_block(""))
        );
        assert_eq!(
            p("текст\n$$\nформула\n$$"),
            format!("<p>текст</p>\n{}", math_block("формула\n"))
        );
        // контейнеры: в цитате и пункте — тот же разрыв
        assert_eq!(
            p("> $$x = 1\n> $$\n> ещё"),
            format!(
                "<blockquote>\n{}<p>ещё</p>\n</blockquote>\n",
                math_block("x = 1\n")
            )
        );
        assert_eq!(
            p("- $$x = 1\n  $$\n\n- b"),
            format!(
                "<ul>\n<li>\n{}</li>\n<li>\n<p>b</p>\n</li>\n</ul>\n",
                math_block("x = 1\n")
            )
        );
        // ленивая строка `$$` после пункта закрывает его пару
        assert_eq!(
            p("- текст $$x = 1\n$$\n\n- b"),
            format!(
                "<ul>\n<li>\n<p>текст</p>\n{}</li>\n<li>\n<p>b</p>\n</li>\n</ul>\n",
                math_block("x = 1\n")
            )
        );
        // в контейнерах доллары обязаны совпадать со скобками вплоть до того,
        // что видят трекеры цитаты и списка: свободность списка и ленивые
        // строки после закрывающей. Вердикт трекер считает по буферу ДО
        // строки-кандидата — иначе та сама для него граница абзаца
        assert_eq!(
            p("- $$x = 1\n  $$\n\n  ещё\n"),
            format!(
                "<ul>\n<li>\n{}<p>ещё</p>\n</li>\n</ul>\n",
                math_block("x = 1\n")
            )
        );
        assert_eq!(
            p("- $$x = 1\n  $$\nленивая строка\n"),
            format!(
                "<ul>\n<li>\n{}ленивая строка</li>\n</ul>\n",
                math_block("x = 1\n")
            )
        );
        for (dollars, brackets) in [
            ("- $$x = 1\n  $$\n\n  ещё\n", "- \\[x = 1\n  \\]\n\n  ещё\n"),
            (
                "- $$x = 1\n  $$\nленивая строка\n",
                "- \\[x = 1\n  \\]\nленивая строка\n",
            ),
            ("- $$x = 1\n  $$\n- b\n", "- \\[x = 1\n  \\]\n- b\n"),
            ("> $$x = 1\n> $$\n> ещё\n", "> \\[x = 1\n> \\]\n> ещё\n"),
            (
                "> $$x = 1\n> $$\nленивая строка\n",
                "> \\[x = 1\n> \\]\nленивая строка\n",
            ),
        ] {
            assert_eq!(p(dollars), p(brackets), "{dollars:?}");
        }
    }

    /// Маска парсера: строки блока формулы и незакрытые блоки.
    #[test]
    fn math_mask() {
        let mask_of = |text: &str| crate::parser::MdParser::new().parse_with_mask(text).1;
        let m = mask_of("#нет\n$$\n#тоже\n$$\n#нет\n");
        assert_eq!(m.math, vec![false, true, true, true, false, false]);
        assert_eq!(m.fenced, vec![false; 6], "формула — не забор кода");
        assert!(m.unclosed_math.is_empty());
        // незакрытый: (строка открывателя, строка сразу за содержимым) —
        // хвостовые пустые строки поглощены, но закрывающая идёт до них
        assert_eq!(mask_of("$$\nx\n").unclosed_math, vec![(0, 2)]);
        assert_eq!(mask_of("$$\nx\n\n\n").unclosed_math, vec![(0, 2)]);
        assert_eq!(
            mask_of("a\n> $$\n> x\n\nb").unclosed_math,
            vec![(1, 3)],
            "в цитате — строка источника"
        );
        let m = mask_of("- $$\n  x\n\n- b");
        assert_eq!(m.unclosed_math, vec![(0, 2)], "в пункте — до конца пункта");
        assert_eq!(m.math, vec![true, true, false, false]);
    }
}

#[cfg(test)]
mod list_table_tests {
    use crate::parser::parse_markdown;

    #[test]
    fn simple_lists() {
        assert_eq!(
            parse_markdown("- один\n- два"),
            "<ul>\n<li>один</li>\n<li>два</li>\n</ul>\n"
        );
        assert_eq!(
            parse_markdown("5. пять\n6. шесть"),
            "<ol start=\"5\">\n<li>пять</li>\n<li>шесть</li>\n</ol>\n"
        );
        // маркированный список прерывает абзац, нумерованный не с 1 — нет
        assert_eq!(
            parse_markdown("текст\n- пункт"),
            "<p>текст</p>\n<ul>\n<li>пункт</li>\n</ul>\n"
        );
        assert_eq!(
            parse_markdown("текст\n5. пункт"),
            "<p>текст\n5. пункт</p>\n"
        );
    }

    #[test]
    fn loose_and_nested() {
        // loose — флаг уровня списка: задевает ВСЕ пункты с телом
        assert_eq!(
            parse_markdown("- a\n\n  b\n- c"),
            "<ul>\n<li>\n<p>a</p>\n<p>b</p>\n</li>\n<li>\n<p>c</p>\n</li>\n</ul>\n"
        );
        // вложенный список
        assert_eq!(
            parse_markdown("- a\n  - b"),
            "<ul>\n<li>a\n<ul>\n<li>b</li>\n</ul>\n</li>\n</ul>\n"
        );
        // смена маркера разрывает список
        assert_eq!(
            parse_markdown("- a\n* b"),
            "<ul>\n<li>a</li>\n</ul>\n<ul>\n<li>b</li>\n</ul>\n"
        );
        assert_eq!(
            parse_markdown("1. a\n2) b"),
            "<ol>\n<li>a</li>\n</ol>\n<ol start=\"2\">\n<li>b</li>\n</ol>\n"
        );
    }

    #[test]
    fn lists_lazy_and_interrupts() {
        // «***» на уровне списка — тематический разрыв, а не пункт
        assert_eq!(
            parse_markdown("- a\n***\n- b"),
            "<ul>\n<li>a</li>\n</ul>\n<hr />\n<ul>\n<li>b</li>\n</ul>\n"
        );
        // забор внутри пункта: пустые строки в нём не делают список loose;
        // тело с блочного тега печатается с новой строки после <li>,
        // пустая info-строка забора не даёт class вовсе
        assert_eq!(
            parse_markdown("- ```\n  x\n\n  y\n  ```"),
            "<ul>\n<li>\n<pre><code>x\n\ny\n</code></pre>\n</li>\n</ul>\n"
        );
    }

    #[test]
    fn gfm_tables() {
        assert_eq!(
            parse_markdown("| A | B |\n|---|---|\n| a1 | b1 |"),
            "<table><thead><tr><th>A</th><th>B</th></tr></thead><tbody><tr><td>a1</td><td>b1</td></tr></tbody></table>\n"
        );
        assert_eq!(
            parse_markdown("| L | C | R |\n|:--|:-:|--:|\n| 1 | 2 | 3 |"),
            "<table><thead><tr><th align=\"left\">L</th><th align=\"center\">C</th><th align=\"right\">R</th></tr></thead><tbody><tr><td align=\"left\">1</td><td align=\"center\">2</td><td align=\"right\">3</td></tr></tbody></table>\n"
        );
        // короткая строка добивается, длинная обрезается до ширины заголовка
        assert_eq!(
            parse_markdown("| a | b |\n|---|---|\n| x |\n| 1 | 2 | 3 |"),
            "<table><thead><tr><th>a</th><th>b</th></tr></thead><tbody><tr><td>x</td><td></td></tr><tr><td>1</td><td>2</td></tr></tbody></table>\n"
        );
        // таблица прерывает абзац
        assert_eq!(
            parse_markdown("текст\n| a |\n|---|\n| 1 |"),
            "<p>текст</p>\n<table><thead><tr><th>a</th></tr></thead><tbody><tr><td>1</td></tr></tbody></table>\n"
        );
    }
}
