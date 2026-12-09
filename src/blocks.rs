//! Блочный уровень: заборы кода, GFM-ячейки таблиц. Разбор блоков
//! (parseBlocks/parseList) добавляется в M2–M3.

/// Открытый забор кода (md-editor.js:574–580).
#[derive(Debug, Clone, PartialEq)]
pub struct Fence {
    pub ch: u8,
    pub len: usize,
    pub info: String,
}

/// fenceAt: ```-забор не допускает бэктиков в info-строке, ~~~ — любые.
/// info — хвост строки после забора и пробелов/табов (без тримминга хвоста).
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
/// `\|` сохраняется в ячейке для последующего инлайн-разбора.
pub fn split_cells(line: &str) -> Vec<String> {
    let mut l = js_trim(line).to_string();
    if l.starts_with('|') {
        l = l[1..].to_string();
    }
    if l.ends_with('|') {
        // хвостовой «|» без экранирования нечётным числом слэшей — настоящий конец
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

/// isTableSep (md-editor.js:523–529): линейная проверка вместо регулярки с
/// вложенными квантификаторами (в JS она давала катастрофический бэктрекинг).
pub fn is_table_sep(l: &str) -> bool {
    if !l.contains('-') {
        return false;
    }
    split_cells(l).iter().all(|c| {
        let b = c.as_bytes();
        // ^:?-+:?$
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

use crate::util::js_trim;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fences() {
        let f = fence_at("```rust").unwrap();
        assert_eq!((f.ch, f.len, f.info.as_str()), (b'`', 3, "rust"));
        let f = fence_at("  ~~~  a b ").unwrap();
        assert_eq!((f.ch, f.len, f.info.as_str()), (b'~', 3, "a b "));
        // бэктик в info запрещает ```-забор
        assert!(fence_at("```a`b").is_none());
        assert!(fence_at("``a").is_none());
        assert!(fence_at("~~~~ ").is_some());
        assert!(fence_at("code").is_none());
        // закрыватель: тот же символ, длина не меньше
        let f = fence_at("```").unwrap();
        assert!(closes_fence("  `````  ", &f));
        assert!(!closes_fence("~~~", &f));
        assert!(!closes_fence("``` x", &f));
        assert!(!closes_fence("``", &f));
        // ``` не закрывает ~~~ и наоборот
        let g = fence_at("~~~~").unwrap();
        assert!(!closes_fence("```", &g));
    }

    #[test]
    fn table_cells() {
        assert_eq!(split_cells("| a | b |"), vec!["a", "b"]);
        assert_eq!(split_cells("a|b"), vec!["a", "b"]);
        assert_eq!(split_cells(" a |  b |c "), vec!["a", "b", "c"]);
        // экранированный хвостовой «|» остаётся в ячейке
        assert_eq!(split_cells("a\\|b"), vec!["a\\|b"]);
        assert_eq!(split_cells("a\\\\|b"), vec!["a\\\\", "b"]);
        assert_eq!(split_cells(""), vec![""]);
    }

    #[test]
    fn table_sep() {
        assert!(is_table_sep("|---|:--:"));
        assert!(is_table_sep("| :--- | ---: |"));
        assert!(is_table_sep("-|-"));
        assert!(is_table_sep("|---"), "закрывающий «|» не обязателен");
        assert!(!is_table_sep("| --x |"));
        assert!(!is_table_sep("abc"));
        assert!(!is_table_sep("| | |"), "пустые ячейки — не разделитель");
    }
}
