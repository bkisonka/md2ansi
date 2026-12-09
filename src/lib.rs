//! md2ansi — Markdown → ANSI для терминала.
//!
//! Верный порт парсера md-reader (md-editor.js, CommonMark 0.31.2 +
//! GFM-таблицы и зачёркивание, сырой HTML экранируется как текст).
//! Арбитр соответствия — официальный spec-набор 652 примера:
//! вне задокументированных исключений планка 573/573, байт-в-байт
//! (tests/commonmark-spec.json, tests/spec.rs).

mod blocks;
mod entities;
mod tabs;
mod unipunct;
mod util;

pub fn parse_markdown(_text: &str) -> String {
    // Заглушка M0: заполнится портом блоков/инлайнов (M2–M4).
    String::new()
}
