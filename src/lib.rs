//! md2ansi — Markdown → ANSI для терминала.
//!
//! Верный порт парсера md-reader (md-editor.js, CommonMark 0.31.2 +
//! GFM-таблицы и зачёркивание, сырой HTML экранируется как текст).
//! Арбитр соответствия — официальный spec-набор 652 примера:
//! вне задокументированных исключений планка 573/573, байт-в-байт
//! (tests/commonmark-spec.json, tests/spec.rs).

mod blocks;
mod entities;
mod inline;
mod parser;
mod tabs;
mod unipunct;
mod util;

pub use parser::parse_markdown;
pub use parser::MdParser;
