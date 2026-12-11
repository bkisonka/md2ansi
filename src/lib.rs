//! md2ansi — Markdown → ANSI для терминала.
//!
//! Верный порт парсера md-reader (md-editor.js, CommonMark 0.31.2 +
//! GFM-таблицы и зачёркивание, сырой HTML экранируется как текст).
//! Арбитр соответствия — официальный spec-набор 652 примера:
//! вне задокументированных исключений планка 573/573, байт-в-байт
//! (tests/commonmark-spec.json, tests/spec.rs).
//!
//! Сверх md-reader — одно расширение: формулы `$…$` и `$$…$$` и запись LaTeX
//! `\(...\)`, `\[…\]`. Парсер лишь
//! выделяет формулу в узел (как код-спан), правила разделителей — его часть;
//! рисунок делает модуль `math` (знаки Unicode, двумерная раскладка).
//! Правила — в README, раздел «Формулы».

pub mod ansi;
mod blocks;
pub mod editor;
mod entities;
pub mod filetree;
pub mod highlight;
mod html_events;
mod inline;
pub mod input;
pub mod lint;
pub mod math;
mod parser;
pub mod render_terminal;
mod tabs;
pub mod tty;
pub mod tui;
mod unipunct;
mod util;
pub mod width;

/// Маска дословных зон и отчёт о формулах — то, что `lint` и `fix` принимают
/// от `MdParser::parse_with_mask`.
pub use blocks::{Mask, MathLine, Unpaired};
pub use parser::parse_markdown;
pub use parser::MdParser;
