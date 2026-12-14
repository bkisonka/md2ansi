//! Баннер `info`: рамка с текстом. У mermaid это «диаграмма» без схемы —
//! просто объявление; терминал рисует рамку с текстом по центру.
//!
//! Разбор строгий: нет закрывающего `showInfo` или нет текста — исходник.

use super::canvas::{Canvas, Pen};
use super::dots::{Grid, Inks};
use super::layout::{self, Output};
use crate::ansi::Style;
use crate::width::str_width;

/// поля рамки: отступ текста от борта
const PAD: usize = 2;

pub(crate) struct Diagram {
    text: Vec<String>,
}

pub(crate) fn parse(src: &str) -> Option<Diagram> {
    let mut text: Vec<String> = Vec::new();
    let mut headed = false;
    let mut closed = false;
    for line in src.lines() {
        let raw = line.trim();
        if closed {
            // всё после `showInfo` — ничего структурного
            if !raw.is_empty() && !raw.starts_with("%%") {
                return None;
            }
            continue;
        }
        if raw.is_empty() || raw.starts_with("%%") {
            continue;
        }
        if !headed {
            if !raw.eq_ignore_ascii_case("info") {
                return None;
            }
            headed = true;
            continue;
        }
        if raw.eq_ignore_ascii_case("showInfo") {
            closed = true;
            continue;
        }
        text.push(raw.to_string());
    }
    if !headed || !closed || text.is_empty() {
        return None;
    }
    Some(Diagram { text })
}

/// ширина нутра рамки в клетках
fn inner(text: &[String]) -> isize {
    text.iter().map(|l| str_width(l)).max().unwrap_or(0) as isize
}

pub(crate) fn draw(d: &Diagram, width: usize, look: layout::Look<'_>) -> Option<Output> {
    let w = inner(&d.text) as usize + 2 * PAD + 2;
    let h = d.text.len() + 2 * PAD;
    if w > width {
        return None;
    }
    let brief = super::surface::brief(look, 1_000);
    let plain = Style::default();
    brief.draw(
        w,
        h,
        |cv| canvas(&d.text, cv),
        |r| {
            // рамка в полу-клетках: контур прямоугольника
            let (x0, y0) = (0.5, 1.0);
            let (ww, hh) = ((w - 1) as f32, 2.0 * (h - 1) as f32);
            r.line((x0, y0), (x0 + ww, y0));
            r.line((x0 + ww, y0), (x0 + ww, y0 + hh));
            r.line((x0 + ww, y0 + hh), (x0, y0 + hh));
            r.line((x0, y0 + hh), (x0, y0));
        },
        |g, _ink: &Inks| grid(&d.text, g, plain),
    )
}

/// знаковый рисунок: рамка и текст по центру
fn canvas(text: &[String], cv: &mut Canvas) {
    let w = inner(text);
    let right = w + 2 * PAD as isize + 1;
    let bottom = (text.len() + 2 * PAD) as isize - 1;
    for x in 1..right {
        cv.put(x, 0, '─', Pen::Line);
        cv.put(x, bottom, '─', Pen::Line);
    }
    for y in 1..bottom {
        cv.put(0, y, '│', Pen::Line);
        cv.put(right, y, '│', Pen::Line);
    }
    for (x, y, c) in [
        (0, 0, '┌'),
        (right, 0, '┐'),
        (0, bottom, '└'),
        (right, bottom, '┘'),
    ] {
        cv.put(x, y, c, Pen::Line);
    }
    centered(text, |x, y, l, pen| cv.text(x, y, l, pen));
}

fn grid(text: &[String], g: &mut Grid, plain: Style) {
    let line_style = Style::default();
    let w = inner(text);
    let right = w + 2 * PAD as isize + 1;
    let bottom = (text.len() + 2 * PAD) as isize - 1;
    for x in 1..right {
        g.text(x, 0, "─", line_style);
        g.text(x, bottom, "─", line_style);
    }
    for y in 1..bottom {
        g.text(0, y, "│", line_style);
        g.text(right, y, "│", line_style);
    }
    for (x, y, c) in [
        (0, 0, "┌"),
        (right, 0, "┐"),
        (0, bottom, "└"),
        (right, bottom, "┘"),
    ] {
        g.text(x, y, c, line_style);
    }
    centered(text, |x, y, l, _s| g.text(x, y, l, plain));
}

/// текст строками по центру нутра рамки
fn centered(text: &[String], mut put: impl FnMut(isize, isize, &str, Pen)) {
    let span = inner(text) + 2 * PAD as isize;
    for (k, line) in text.iter().enumerate() {
        let y = (PAD + k) as isize;
        let x = 1 + (span - str_width(line) as isize) / 2;
        put(x, y, line, Pen::Text);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parsed(src: &str) -> Diagram {
        parse(src).expect("баннер разобран")
    }

    #[test]
    fn text_between_info_and_show() {
        let d = parsed("info\n  Это важное объявление\nshowInfo\n");
        assert_eq!(d.text, ["Это важное объявление"]);
    }

    #[test]
    fn broken_source() {
        // нет showInfo
        assert!(parse("info\n  текст\n").is_none());
        // нет текста
        assert!(parse("info\nshowInfo\n").is_none());
        // мусор после showInfo
        assert!(parse("info\n  текст\nshowInfo\n  хвост\n").is_none());
        // не то
        assert!(parse("journey\n  Т: 1: Я\n").is_none());
    }

    #[test]
    fn drawn_as_frame() {
        let d = parsed("info\n  Привет\nshowInfo\n");
        let out = draw(&d, 60, layout::Look::Lines).expect("нарисован");
        let Output::Rows(picture) = out else {
            panic!("знаковый путь");
        };
        let rows: Vec<String> = picture
            .iter()
            .map(|r| r.iter().map(|(_, t)| t.as_str()).collect())
            .collect();
        assert!(rows.iter().any(|r| r.contains('┌')), "{rows:?}");
        assert!(rows.iter().any(|r| r.contains("Привет")), "{rows:?}");
    }

    #[test]
    fn too_wide_is_source() {
        let d = parsed("info\n  очень длинная строка объявления, которая не влезает\nshowInfo\n");
        assert!(draw(&d, 30, layout::Look::Lines).is_none());
    }
}
