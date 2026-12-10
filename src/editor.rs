//! Буфер редактора: строки, курсор (в СИМВОЛАХ), операции правки и навигации.
//! Чистая логика без IO — тестируется напрямую. Вертикальная навигация —
//! по экранным строкам, а они зависят от ширины панели, поэтому живёт в tui.rs.

#[derive(Debug, Clone)]
pub struct Editor {
    pub lines: Vec<String>,
    pub row: usize,
    pub col: usize, // в символах
}

impl Editor {
    pub fn new(text: &str) -> Self {
        let lines: Vec<String> = if text.is_empty() {
            vec![String::new()]
        } else {
            text.split('\n').map(str::to_string).collect()
        };
        Self {
            lines,
            row: 0,
            col: 0,
        }
    }

    pub fn text(&self) -> String {
        self.lines.join("\n")
    }

    pub fn line_count(&self) -> usize {
        self.lines.len()
    }

    fn line_len(&self, row: usize) -> usize {
        self.lines[row].chars().count()
    }

    /* ===== правка ===== */

    pub fn insert_char(&mut self, c: char) {
        let byte = byte_col(&self.lines[self.row], self.col);
        self.lines[self.row].insert(byte, c);
        self.col += 1;
    }

    pub fn insert_str(&mut self, s: &str) {
        for (i, part) in s.split('\n').enumerate() {
            if i > 0 {
                self.enter();
            }
            for c in part.chars() {
                self.insert_char(c);
            }
        }
    }

    /// Backspace: символ слева; в начале строки — склейка с предыдущей.
    pub fn backspace(&mut self) -> bool {
        if self.col > 0 {
            let byte = byte_col(&self.lines[self.row], self.col - 1);
            self.lines[self.row].remove(byte);
            self.col -= 1;
            true
        } else if self.row > 0 {
            let prev_len = self.line_len(self.row - 1);
            let cur = self.lines[self.row].clone();
            self.lines[self.row - 1].push_str(&cur);
            self.lines.remove(self.row);
            self.row -= 1;
            self.col = prev_len;
            true
        } else {
            false
        }
    }

    /// Delete: символ справа; в конце строки — склейка со следующей.
    pub fn delete(&mut self) -> bool {
        if self.col < self.line_len(self.row) {
            let byte = byte_col(&self.lines[self.row], self.col);
            self.lines[self.row].remove(byte);
            true
        } else if self.row + 1 < self.lines.len() {
            let next = self.lines[self.row + 1].clone();
            self.lines[self.row].push_str(&next);
            self.lines.remove(self.row + 1);
            true
        } else {
            false
        }
    }

    /// Enter: разрез строки.
    pub fn enter(&mut self) {
        let byte = byte_col(&self.lines[self.row], self.col);
        let tail = self.lines[self.row][byte..].to_string();
        self.lines[self.row].truncate(byte);
        self.lines.insert(self.row + 1, tail);
        self.row += 1;
        self.col = 0;
    }

    /* ===== навигация ===== */

    pub fn left(&mut self) {
        if self.col > 0 {
            self.col -= 1;
        } else if self.row > 0 {
            self.row -= 1;
            self.col = self.line_len(self.row);
        }
    }

    pub fn right(&mut self) {
        if self.col < self.line_len(self.row) {
            self.col += 1;
        } else if self.row + 1 < self.lines.len() {
            self.row += 1;
            self.col = 0;
        }
    }

    /// Начало логической строки (экранные начала — в tui.rs: нужна ширина).
    pub fn home(&mut self) {
        self.col = 0;
    }

    /// Конец логической строки.
    pub fn end(&mut self) {
        self.col = self.line_len(self.row);
    }
}

/// Байтовая позиция n-го символа строки.
fn byte_col(s: &str, col_chars: usize) -> usize {
    s.char_indices()
        .nth(col_chars)
        .map(|(i, _)| i)
        .unwrap_or(s.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn insert_and_cursor() {
        let mut e = Editor::new("абв");
        e.end(); // курсор в конец строки
        for c in "гд".chars() {
            e.insert_char(c);
        }
        assert_eq!(e.text(), "абвгд");
        assert_eq!((e.row, e.col), (0, 5));
        // юникод: col в символах, а не байтах
        let mut e = Editor::new("");
        e.insert_char('ж'); // 2 байта
        assert_eq!(e.col, 1);
        e.insert_char('😀'); // 4 байта
        assert_eq!(e.col, 2);
        assert_eq!(e.text(), "ж😀");
    }

    #[test]
    fn backspace_joins_lines() {
        let mut e = Editor::new("abc\nxyz");
        e.row = 1;
        e.col = 0;
        assert!(e.backspace());
        assert_eq!(e.text(), "abcxyz");
        assert_eq!((e.row, e.col), (0, 3));
        // в начале документа backspace не делает ничего
        e.home();
        assert!(!e.backspace());
        assert_eq!(e.text(), "abcxyz");
    }

    #[test]
    fn delete_joins_forward() {
        let mut e = Editor::new("abc\nxyz");
        e.row = 0;
        e.col = 3;
        assert!(e.delete());
        assert_eq!(e.text(), "abcxyz");
        // в конце документа delete не делает ничего
        e.end();
        assert!(!e.delete());
        assert_eq!(e.text(), "abcxyz");
    }

    #[test]
    fn enter_splits() {
        let mut e = Editor::new("одиндва");
        e.col = 4;
        e.enter();
        assert_eq!(e.text(), "один\nдва");
        assert_eq!((e.row, e.col), (1, 0));
    }

    #[test]
    fn navigation_edges() {
        let mut e = Editor::new("ab\ncd");
        e.left();
        assert_eq!(e.col, 0);
        e.left();
        assert_eq!((e.row, e.col), (0, 0), "left в начале не выходит за буфер");
        e.right();
        e.right();
        e.right(); // третий переносит на строку 1 (col == длина строки 0)
        assert_eq!((e.row, e.col), (1, 0));
        e.end();
        assert_eq!(e.col, 2);
        e.right();
        assert_eq!((e.row, e.col), (1, 2), "right в конце не выходит за буфер");
        e.home();
        assert_eq!(e.col, 0);
    }

    #[test]
    fn empty_buffer_roundtrip() {
        let mut e = Editor::new("");
        assert_eq!(e.line_count(), 1);
        e.insert_str("привет\nмир");
        assert_eq!(e.text(), "привет\nмир");
        assert_eq!(e.line_count(), 2);
    }
}
