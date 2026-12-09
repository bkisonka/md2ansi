//! Драйвер parseMarkdown (md-editor.js:1046–1061): нормализация переводов
//! строк и NUL, два прохода (сбор определений ссылок, затем рендер),
//! маска заборов для линтера.

use std::cell::RefCell;

use crate::blocks::{parse_blocks, BlockCtx, BlockOpts, Mask, Refs};
use crate::tabs::Tabs;

pub struct MdParser {
    tabs: Tabs,
}

impl Default for MdParser {
    fn default() -> Self {
        Self::new()
    }
}

impl MdParser {
    pub fn new() -> Self {
        Self { tabs: Tabs::new() }
    }

    /// Кэш раскрытия табов (нужен линтеру для fallback-скана заборов).
    pub fn tabs(&self) -> &Tabs {
        &self.tabs
    }

    /// Только HTML (маска не нужна).
    pub fn parse(&self, text: &str) -> String {
        self.parse_with_mask(text).0
    }

    /// HTML + маска заборов (для --lint в M5).
    pub fn parse_with_mask(&self, text: &str) -> (String, Mask) {
        // NUL заменяется на U+FFFD (правило безопасности спеки);
        // \r\n и lone \r — к \n
        let normalized = text
            .replace("\r\n", "\n")
            .replace('\r', "\n")
            .replace('\0', "\u{FFFD}");
        let lines: Vec<String> = normalized.split('\n').map(str::to_string).collect();
        // кэш табов живёт один вызов parse (в JS — new Map на вызов)
        self.tabs.reset();
        let mut refs = Refs::default();
        // проход 1: собираются определения ссылок (регистрируются глобально)
        parse_blocks(
            &self.tabs,
            &lines,
            BlockOpts {
                refs: &mut refs,
                tight: false,
                depth: 0,
                collect: true,
                ctx: None,
            },
        );
        // проход 2: рендер + контекст маски заборов для линтера
        let mask = RefCell::new(Mask {
            fenced: vec![false; lines.len()],
            unclosed: Vec::new(),
        });
        let origin: Vec<i64> = (0..lines.len() as i64).collect();
        let html = parse_blocks(
            &self.tabs,
            &lines,
            BlockOpts {
                refs: &mut refs,
                tight: false,
                depth: 0,
                collect: false,
                ctx: Some(BlockCtx {
                    origin: &origin,
                    mask: Some(&mask),
                }),
            },
        );
        (html, mask.into_inner())
    }
}

/// Точка входа совместимости с тестами: парс по умолчанию.
pub fn parse_markdown(text: &str) -> String {
    thread_local! {
        static P: MdParser = MdParser::new();
    }
    P.with(|p| p.parse(text))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crlf_and_nul() {
        let p = MdParser::new();
        assert_eq!(p.parse("a\r\nb\rc"), "<p>a\nb\nc</p>\n");
        assert_eq!(p.parse("a\0b"), "<p>a\u{FFFD}b</p>\n");
    }

    #[test]
    fn two_pass_refs() {
        let p = MdParser::new();
        // определение ссылок внутри цитаты регистрируется глобально
        assert_eq!(
            p.parse("> [a]: /url\n\n[x][a]"),
            "<blockquote>\n</blockquote>\n<p><a href=\"/url\">x</a></p>\n",
            "определения из цитат видны на верхнем уровне"
        );
    }
}
