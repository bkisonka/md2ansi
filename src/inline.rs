//! Инлайновый разбор (md-editor.js:204–503): сканер слева направо с узлами
//! text/html/delimiter и стеком акцентов на фикс-точке.
//!
//! Алгоритм акцентов — по CommonMark: серии разделителей с правилами
//! фланкинга (открытия/закрытия), стек пар, правило «сумма длин кратна трём».
//! Приоритеты — как в эталоне, из порядка сканирования слева направо:
//! скобки ссылки не закрываются внутри код-спанов и автоссылок.

use crate::blocks::Refs;
use crate::entities::{decode_entities, decode_entity};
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
        b'\\' | b'`' | b'<' | b'_' | b'~' | b'[' | b'*' | b'&' | b'\n'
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

pub fn render_inline(raw: &str, refs: &Refs) -> String {
    render_inline_depth(raw, refs, 0)
}

pub fn render_inline_depth(raw: &str, refs: &Refs, depth: usize) -> String {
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
                parse_link_at(raw, i, refs, depth, is_img)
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
                    orig: o_orig,
                    cc: o_cc,
                    ..
                } = &nodes[cand]
                {
                    if *o_ch != n_ch {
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
        let mut d = String::new();
        if b.get(k) == Some(&b'<') {
            // угловой адрес: закрывается '>' с учётом экранирования, без переносов
            let mut close = None;
            let mut j = k + 1;
            while j < b.len() {
                if b[j] == b'\n' {
                    return None;
                }
                if b[j] == b'\\' {
                    j += 2;
                    continue;
                }
                if b[j] == b'>' {
                    close = Some(j);
                    break;
                }
                j += 1;
            }
            let close = close?;
            d = raw[k + 1..close].to_string();
            k = close + 1;
        } else {
            // голый адрес со сбалансированными скобками
            let mut bal = 0i64;
            while k < b.len() {
                let ch = b[k];
                if ch == b'\\' && k + 1 < b.len() {
                    // экранирование переносится целиком (символ после слэша)
                    d.push('\\');
                    let next = raw[k + 1..].chars().next().unwrap();
                    d.push(next);
                    k += 1 + next.len_utf8();
                    continue;
                }
                if crate::util::is_ascii_ws(ch as char) && bal == 0 {
                    break;
                }
                if ch == b'(' {
                    bal += 1;
                    d.push('(');
                    k += 1;
                    continue;
                }
                if ch == b')' {
                    if bal == 0 {
                        break;
                    }
                    bal -= 1;
                    d.push(')');
                    k += 1;
                    continue;
                }
                let ch_len = raw[k..].chars().next().map(char::len_utf8).unwrap_or(1);
                d.push_str(&raw[k..k + ch_len]);
                k += ch_len;
            }
            if bal != 0 {
                return None; // незакрытые скобки в адресе
            }
        }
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
        // полная ссылка [текст][id]
        let close = raw[k + 1..].find(']').map(|r| r + k + 1)?;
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
        let alt = inline_text(label, refs, depth + 1);
        return Some(LinkParsed {
            html: format!("<img src=\"{}\" alt=\"{}\"{t} />", esc(&href), esc(&alt)),
            end,
        });
    }
    // ссылка не может содержать другую ссылку: внутренняя имеет приоритет
    let label_html = render_inline_depth(label, refs, depth + 1);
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
fn inline_text(raw: &str, refs: &Refs, depth: usize) -> String {
    let html = render_inline_depth(raw, refs, depth);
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
                        with_alt.push_str(&decode_entities(alt));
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
        render_inline(s, &Refs::default())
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
        render_inline(s, &rr)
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
