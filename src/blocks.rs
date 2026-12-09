//! Блочный уровень парсера — верный порт md-editor.js:504–1041.
//!
//! Построчный рекурсивный спуск по модели эталонной реализации CommonMark:
//! фиксированный порядок распознавания блоков, ленивые продолжения абзацев
//! (LAZY_MARK), два прохода для определений ссылок (collect), потолок
//! глубины контейнеров 50. Списки (parseList) и GFM-таблицы добавляются в M3.

use std::cell::RefCell;

use crate::inline::render_inline;
use crate::tabs::Tabs;
use crate::util::{contains_unescaped_bracket, esc, is_blank_line, js_trim, normalize_label, unescape_string};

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

/* ===== Маска заборов для линтера (M5) ===== */

#[derive(Default)]
pub struct Mask {
    pub fenced: Vec<bool>,
    pub unclosed: Vec<usize>,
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
fn match_atx_content<'l>(l: &'l str) -> Option<(usize, &'l str)> {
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
        if crate::blocks::fence_at(s).is_some() {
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
/// только непустым пунктом.
pub fn interrupts_non_list(l: &str, next: Option<&str>, tabs: &Tabs) -> bool {
    if fence_at(l).is_some() {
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

pub fn interrupts_paragraph(l: &str, next: Option<&str>, tabs: &Tabs) -> bool {
    if interrupts_non_list(l, next, tabs) {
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
    // адрес
    let dest: String;
    if b.get(k) == Some(&b'<') {
        let mut close = None;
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
                close = Some(j);
                break;
            }
            j += 1;
        }
        let close = close?;
        dest = s[k + 1..close].to_string();
        k = close + 1;
    } else {
        let mut bal = 0i64;
        let mut d = String::new();
        let mut j = k;
        while j < b.len() {
            let c = b[j];
            if c == b'\\' && j + 1 < b.len() {
                d.push_str(&s[j..j + 2]);
                j += 2;
                continue;
            }
            if crate::util::is_ascii_ws(c as char) && bal == 0 {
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
            // много-байтовый символ копируем целиком (граница уже на j)
            let ch_len = s[j..].chars().next().map(char::len_utf8).unwrap_or(1);
            d.push_str(&s[j..j + ch_len]);
            j += ch_len;
        }
        if bal != 0 || d.is_empty() {
            return None;
        }
        dest = d;
        k = j;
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
                t.push_str(&s[j..j + 2]);
                j += 2;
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
    Some(LinkDefScan { label, dest, title, lines })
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
            refs.map.insert(id, RefDef { url: d.dest, title: d.title });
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
                return Some(Fence { ch: b'`', len: n, info: line[k..].to_string() });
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
                return Some(Fence { ch: b'~', len: n, info: line[k..].to_string() });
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

/* ===== Главный блочный цикл (md-editor.js:845–1041) ===== */

pub fn parse_blocks(tabs: &Tabs, lines: &[String], mut opts: BlockOpts) -> String {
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
            if i < lines.len() {
                i += 1;
            }
            mark_fenced(opts.ctx.as_ref(), open_idx, i, unclosed, open_idx);
            if opts.collect {
                continue;
            }
            if unclosed {
                // у незакрытого фенса хвостовые пустые строки не входят
                while buf.last().map(|l| js_trim(l).is_empty()).unwrap_or(false) {
                    buf.pop();
                }
            }
            let content: Vec<String> = buf
                .iter()
                .map(|l| {
                    let ex = tabs.expand(l);
                    let lead = leading_spaces(&ex);
                    // содержимое теряет отступ до уровня открывающего забора
                    ex[lead.min(fence_indent)..].to_string()
                })
                .collect();
            let joined = format!(
                "{}{}",
                content.join("\n"),
                if content.is_empty() { "" } else { "\n" }
            );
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
            mark_fenced(opts.ctx.as_ref(), code_start, i, false, usize::MAX);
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
            None => match_atx_content(&line).map(|(hashes, content)| {
                (hashes, trim_end_sp(content).to_string())
            }),
        };
        if let Some((hashes, content)) = atx {
            let lvl = hashes - leading_spaces(&line);
            frags.push(format!(
                "<h{lvl}>{}</h{lvl}>\n",
                render_inline(&content, opts.refs)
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
            while i < lines.len() {
                let ex = tabs.expand(&lines[i]);
                if is_quote_line(&ex) {
                    let inner = strip_quote_prefix(&ex).unwrap_or(&ex);
                    buf.push(inner.to_string());
                    if let Some(ctx) = &opts.ctx {
                        buf_origin.push(ctx.origin[i]);
                    }
                    para_open = para_open_after(inner);
                    i += 1;
                    continue;
                }
                let next = lines.get(i + 1).map(|l| tabs.expand(l));
                if !js_trim(&ex).is_empty()
                    && para_open
                    && !interrupts_paragraph(&ex, next.as_deref(), tabs)
                {
                    buf.push(if ex.starts_with(LAZY_MARK) {
                        ex
                    } else {
                        format!("{LAZY_MARK}{ex}")
                    });
                    if let Some(ctx) = &opts.ctx {
                        buf_origin.push(ctx.origin[i]);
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

        /* --- список (M3) --- */
        // добавляется портом parseList; пока список-строки уходят в абзац

        /* --- абзац (+ setext-заголовок) --- */
        let mut buf: Vec<String> = Vec::new();
        let mut setext_line: isize = -1;
        let mut setext = 0u8;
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
                if interrupts_paragraph(&l, next.as_deref(), tabs) {
                    break;
                }
            }
            // ведущие пробелы строк-продолжений — блочный отступ, в текст не попадают
            let stripped = l.strip_prefix(LAZY_MARK).unwrap_or(&l);
            buf.push(stripped.trim_start_matches([' ', '\t']).to_string());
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
            let joined = rest
                .iter()
                .map(|x| trim_end_sp(x))
                .collect::<Vec<_>>()
                .join("\n");
            frags.push(format!(
                "<h{setext}>{}</h{setext}>\n",
                render_inline(&joined, opts.refs)
            ));
            i = setext_line as usize + 1;
        } else {
            frags.push(render_paragraph(rest, opts.refs, opts.tight));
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
/// `unclosed_open` — индекс открывателя для списка незакрытых (usize::MAX — нет).
fn mark_fenced(
    ctx: Option<&BlockCtx>,
    from: usize,
    to: usize,
    unclosed: bool,
    unclosed_open: usize,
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
        m.unclosed.push(unclosed_open);
    }
}

/// renderParagraph (md-editor.js:496–503): весь абзац — один инлайн-проход,
/// акценты и жёсткие переносы работают через границы строк.
fn render_paragraph(lines: &[String], refs: &Refs, tight: bool) -> String {
    let mut body = lines.join("\n");
    body = trim_end_sp(&body).to_string();
    let out = render_inline(&body, refs);
    if tight {
        out
    } else {
        format!("<p>{out}</p>\n")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
        assert_eq!(
            p("~~~\n<a>\n~~~"),
            "<pre><code>&lt;a&gt;\n</code></pre>\n"
        );
        assert_eq!(
            p("```\nunclosed"),
            "<pre><code>unclosed\n</code></pre>\n"
        );
        assert_eq!(p("    code\n    line"), "<pre><code>code\nline\n</code></pre>\n");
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

    #[test]
    fn link_definitions() {
        assert_eq!(p("[a]: /url"), "");
        assert_eq!(
            p("[a]: /url\n\n[text][a]"),
            "<p>[text][a]</p>\n",
            "инлайны в M2-скелете не разрешают ссылки"
        );
    }
}
