//! Лента времени (`timeline`): периоды и события вдоль вертикальной оси,
//! секции — жирными заголовками. У mermaid лента горизонтальна; в терминале
//! ось вертикальна: период слева от оси, события справа.
//!
//! Разбор строгий: строка данных без двоеточия после периода — исходник.
//! Направление (`TD:`, `LR:`) не влияет на вертикальную ось — принимается и
//! пропускается.

use super::canvas::{Canvas, Pen, Stroke};
use super::dots::{Grid, Inks};
use super::label::clean_label;
use super::layout::{self, Output};
use crate::ansi::Style;
use crate::width::str_width;

/// пределы: что больше — исходник
const MAX_PERIODS: usize = 100;
const MAX_EVENTS: usize = 300;
const MAX_CELLS: usize = 120_000;
/// зазор между осью и событиями
const GAP: usize = 2;
/// поля канвы
const MARGIN: usize = 2;

struct Period {
    label: String,
    events: Vec<String>,
}

struct Section {
    name: Option<String>,
    periods: Vec<Period>,
}

pub(crate) struct Diagram {
    title: Option<String>,
    sections: Vec<Section>,
}

/// строка начинается с ключевого слова целиком — остаток строки
fn keyword_arg<'a>(raw: &'a str, kw: &str) -> Option<&'a str> {
    let mut head = raw.chars().take(kw.len()).collect::<String>();
    head.make_ascii_lowercase();
    let mut kw_lc = kw.to_string();
    kw_lc.make_ascii_lowercase();
    if head == kw_lc {
        let rest = &raw[head.len()..];
        if rest.chars().next().is_some_and(|c| !c.is_alphanumeric()) {
            return Some(rest);
        }
    }
    None
}

pub(crate) fn parse(src: &str) -> Option<Diagram> {
    let mut title = None;
    let mut sections = vec![Section {
        name: None,
        periods: Vec::new(),
    }];
    let mut headed = false;
    for line in src.lines() {
        let raw = line.trim();
        if raw.is_empty() || raw.starts_with("%%") {
            continue;
        }
        if !headed {
            // `timeline` с необязательным направлением `TD:`/`LR:`
            let word: String = raw.chars().take_while(|c| c.is_alphabetic()).collect();
            if !word.eq_ignore_ascii_case("timeline") {
                return None;
            }
            let rest = raw[word.len()..].trim();
            if !rest.is_empty()
                && !rest.eq_ignore_ascii_case("td:")
                && !rest.eq_ignore_ascii_case("lr:")
            {
                return None;
            }
            headed = true;
            continue;
        }
        if let Some(rest) = keyword_arg(raw, "title") {
            title = Some(clean_label(rest.trim()));
            continue;
        }
        if let Some(rest) = keyword_arg(raw, "section") {
            let name = clean_label(rest.trim());
            sections.push(Section {
                name: (!name.is_empty()).then_some(name),
                periods: Vec::new(),
            });
            continue;
        }
        // `период : событие : событие`
        let (label, rest) = raw.split_once(':')?;
        let label = clean_label(label.trim());
        if label.is_empty() {
            return None;
        }
        let events: Vec<String> = rest
            .split(':')
            .map(|e| clean_label(e.trim()))
            .filter(|e| !e.is_empty())
            .collect();
        let last = sections.last_mut()?;
        if last.periods.len() >= MAX_PERIODS
            || last.periods.iter().map(|p| p.events.len()).sum::<usize>() + events.len()
                >= MAX_EVENTS
        {
            return None;
        }
        last.periods.push(Period { label, events });
    }
    if !headed {
        return None;
    }
    // пустая лента разбирается в пустой рисунок — отбросит раскладка
    sections.retain(|s| s.name.is_some() || !s.periods.is_empty());
    Some(Diagram { title, sections })
}

/// строка рисунка
enum Row {
    Title(String),
    Section(String),
    /// период: подпись справа налево до оси, кружок на оси
    Period(String),
    /// событие: правее оси
    Event(String),
}

/// колонка оси: правее самого широкого периода
fn spine_of(rows: &[Row]) -> usize {
    rows.iter()
        .filter_map(|r| match r {
            Row::Period(label) => Some(str_width(label)),
            _ => None,
        })
        .max()
        .unwrap_or(0)
        + GAP
}

fn layout_of(d: &Diagram) -> Vec<Row> {
    let spine = spine_of(&rows_of(d));
    let mut rows = Vec::new();
    if let Some(title) = &d.title {
        rows.push(Row::Title(title.clone()));
    }
    for section in &d.sections {
        if let Some(name) = &section.name {
            rows.push(Row::Section(name.clone()));
        }
        for p in &section.periods {
            rows.push(Row::Period(p.label.clone()));
            for e in &p.events {
                rows.push(Row::Event(e.clone()));
            }
        }
    }
    let _ = spine;
    rows
}

/// ряды без отрисовки — для измерения оси
fn rows_of(d: &Diagram) -> Vec<Row> {
    let mut rows = Vec::new();
    for section in &d.sections {
        for p in &section.periods {
            rows.push(Row::Period(p.label.clone()));
        }
    }
    rows
}

pub(crate) fn draw(d: &Diagram, width: usize, look: layout::Look<'_>) -> Option<Output> {
    let rows = layout_of(d);
    let spine = spine_of(&rows);
    let w = MARGIN
        + rows
            .iter()
            .map(|r| match r {
                Row::Title(t) | Row::Section(t) => str_width(t),
                Row::Period(_) => spine + MARGIN,
                Row::Event(e) => spine + GAP + str_width(e),
            })
            .max()
            .unwrap_or(0)
        + MARGIN;
    let h = rows.len() + 2;
    if w > width {
        return None;
    }
    let brief = super::surface::brief(look, MAX_CELLS);
    // ось идёт от первого периода до конца событий последнего
    let first_period = rows
        .iter()
        .position(|r| matches!(r, Row::Period(_)))
        .unwrap_or(0) as isize
        + 1;
    let last_period = rows.len() as isize;
    brief.draw(
        w,
        h,
        |cv| lines(&rows, spine, first_period, last_period, cv),
        |r| geom(&rows, spine, first_period, last_period, r),
        |g, ink| signs(&rows, g, ink),
    )
}

/// знаковый рисунок: заголовки, периоды у оси, события справа
fn lines(rows: &[Row], spine: usize, first_period: isize, last_period: isize, cv: &mut Canvas) {
    let s = spine as isize;
    cv.vline(s, first_period, last_period, Stroke::Solid);
    // низ оси — не висячий конец: линия продолжается в последнюю строку
    cv.put(s, last_period, '│', Pen::Line);
    for (k, row) in rows.iter().enumerate() {
        let y = k as isize + 1;
        match row {
            Row::Title(t) => cv.text(MARGIN as isize, y, t, Pen::Title),
            Row::Section(t) => cv.text(MARGIN as isize, y, t, Pen::Title),
            Row::Period(label) => {
                let x = s - str_width(label) as isize - 1;
                cv.text(x, y, label, Pen::Text);
                cv.put(s, y, '●', Pen::Line);
            }
            Row::Event(e) => cv.text(s + GAP as isize, y, e, Pen::Text),
        }
    }
}

fn geom(
    rows: &[Row],
    spine: usize,
    first_period: isize,
    last_period: isize,
    r: &mut dyn super::Raster,
) {
    let x = spine as f32 + 0.5;
    r.line(
        (x, 2.0 * first_period as f32 + 1.0),
        (x, 2.0 * last_period as f32 + 1.0),
    );
    for (k, row) in rows.iter().enumerate() {
        if matches!(row, Row::Period(_)) {
            let y = 2.0 * (k as f32 + 1.0) + 1.0;
            r.outline_oval(x, y, 0.45, 0.9);
        }
    }
}

fn signs(rows: &[Row], g: &mut Grid, ink: &Inks) {
    let plain = Style::default();
    let bold = plain.with_bold();
    let line = Style::default().with_color(ink.line.0, ink.line.1, ink.line.2);
    let s = spine_of(rows) as isize;
    for (k, row) in rows.iter().enumerate() {
        let y = k as isize + 1;
        match row {
            Row::Title(t) | Row::Section(t) => g.text(MARGIN as isize, y, t, bold),
            Row::Period(label) => {
                let x = s - str_width(label) as isize - 1;
                g.text(x, y, label, plain);
                g.text(s, y, "●", line);
            }
            Row::Event(e) => g.text(s + GAP as isize, y, e, plain),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parsed(src: &str) -> Diagram {
        parse(src).expect("лента разобрана")
    }

    #[test]
    fn periods_events_and_sections() {
        let d = parsed(
            "timeline\n  title История\n  2002 : LinkedIn\n  2004 : Facebook : Google\n  section Новое время\n  Industry 4.0 : Роботы\n",
        );
        assert_eq!(d.title.as_deref(), Some("История"));
        assert_eq!(d.sections.len(), 2);
        assert_eq!(d.sections[0].periods.len(), 2);
        assert_eq!(d.sections[0].periods[1].events, ["Facebook", "Google"]);
        assert_eq!(d.sections[1].name.as_deref(), Some("Новое время"));
    }

    #[test]
    fn broken_source() {
        // строка данных без двоеточия
        assert!(parse("timeline\n  2002 LinkedIn\n").is_none());
        // период без имени
        assert!(parse("timeline\n  : событие\n").is_none());
        // не то
        assert!(parse("gantt\n  x : y\n").is_none());
        // пустая лента разбирается, но секций нет
        assert!(parse("timeline\n").unwrap().sections.is_empty());
    }

    #[test]
    fn direction_is_accepted() {
        assert!(parse("timeline TD:\n  2002 : LinkedIn\n").is_some());
        assert!(parse("timeline LR:\n  2002 : LinkedIn\n").is_some());
    }

    #[test]
    fn drawn_along_the_spine() {
        let d = parsed(
            "timeline\n  title История\n  2002 : LinkedIn : Facebook\n  section Теперь\n  2020 : Роботы\n",
        );
        let out = draw(&d, 60, layout::Look::Lines).expect("нарисована");
        let Output::Rows(picture) = out else {
            panic!("знаковый путь");
        };
        let text: String = picture
            .iter()
            .map(|r| r.iter().map(|(_, t)| t.as_str()).collect::<String>())
            .collect::<Vec<_>>()
            .join("\n");
        for label in [
            "История",
            "2002",
            "LinkedIn",
            "Facebook",
            "Теперь",
            "2020",
            "Роботы",
            "●",
        ] {
            assert!(text.contains(label), "{label}: {text}");
        }
        // ось соединяет точки периодов
        assert!(text.contains('│'), "{text}");
    }

    #[test]
    fn too_wide_is_source() {
        let d = parsed("timeline\n  2002 : очень длинное название события, которое не влезает в узкую панель\n");
        assert!(draw(&d, 30, layout::Look::Lines).is_none());
    }
}
