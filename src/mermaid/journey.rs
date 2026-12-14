//! Карта пути пользователя (`journey`): секции с задачами; у каждой задачи
//! оценка `1..=5` (насколько приятно) и список участников. У mermaid путь —
//! декоративная зигзаг-лента; в терминале это честный список: оценка —
//! точками, участники — в скобках.
//!
//! Разбор строгий: задача без оценки или с оценкой вне `1..=5` — исходник.

use super::canvas::Pen;
use super::label::clean_label;
use super::layout::{self, Output};
use crate::ansi::Style;
use crate::width::str_width;

/// пределы: что больше — исходник
const MAX_TASKS: usize = 200;
const MAX_CELLS: usize = 120_000;
const MARGIN: usize = 2;

struct Task {
    name: String,
    score: u8,
    people: Vec<String>,
}

struct Section {
    name: String,
    tasks: Vec<Task>,
}

pub(crate) struct Diagram {
    title: Option<String>,
    sections: Vec<Section>,
}

pub(crate) fn parse(src: &str) -> Option<Diagram> {
    let mut title = None;
    let mut sections: Vec<Section> = Vec::new();
    let mut headed = false;
    for line in src.lines() {
        let raw = line.trim();
        if raw.is_empty() || raw.starts_with("%%") {
            continue;
        }
        if !headed {
            if !raw.eq_ignore_ascii_case("journey") {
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
            if name.is_empty() {
                return None;
            }
            sections.push(Section {
                name,
                tasks: Vec::new(),
            });
            continue;
        }
        // `Задача: оценка: люди через запятую`
        let parts: Vec<&str> = raw.split(':').collect();
        if parts.len() != 3 {
            return None;
        }
        let name = clean_label(parts[0].trim());
        let Ok(score) = parts[1].trim().parse::<u8>() else {
            return None;
        };
        if !(1..=5).contains(&score) {
            return None;
        }
        let people: Vec<String> = parts[2]
            .split(',')
            .map(|p| clean_label(p.trim()))
            .filter(|p| !p.is_empty())
            .collect();
        let last = sections.last_mut()?;
        if last.tasks.len() >= MAX_TASKS {
            return None;
        }
        last.tasks.push(Task {
            name,
            score,
            people,
        });
    }
    if !headed {
        return None;
    }
    sections.retain(|s| !s.tasks.is_empty());
    Some(Diagram { title, sections })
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

/// оценка точками: `score` закрашенных из пяти
fn score_dots(score: u8) -> String {
    let n = score.min(5);
    let mut out = "●".repeat(n as usize);
    out.push_str(&"○".repeat(5 - n as usize));
    out
}

/// строка рисунка: (текст, отступ, жирный)
struct Row {
    x: usize,
    text: String,
    bold: bool,
}

fn layout_of(d: &Diagram) -> Vec<Row> {
    let mut rows = Vec::new();
    if let Some(title) = &d.title {
        rows.push(Row {
            x: MARGIN,
            text: title.clone(),
            bold: true,
        });
    }
    for section in &d.sections {
        rows.push(Row {
            x: MARGIN,
            text: section.name.clone(),
            bold: true,
        });
        for task in &section.tasks {
            let mut text = format!("{} {}", score_dots(task.score), task.name);
            if !task.people.is_empty() {
                text.push_str(&format!(" ({})", task.people.join(", ")));
            }
            rows.push(Row {
                x: MARGIN + 2,
                text,
                bold: false,
            });
        }
    }
    rows
}

pub(crate) fn draw(
    d: &Diagram,
    width: usize,
    look: layout::Look<'_>,
    roomy: bool,
) -> Option<Output> {
    let _ = roomy;
    let rows = layout_of(d);
    let w = rows
        .iter()
        .map(|r| r.x + str_width(&r.text))
        .max()
        .unwrap_or(0)
        + MARGIN;
    let h = rows.len();
    if w > width || h == 0 {
        return None;
    }
    let brief = super::surface::brief(look, MAX_CELLS);
    let style = |bold: bool| {
        if bold {
            Style::default().with_bold()
        } else {
            Style::default()
        }
    };
    brief.draw(
        w,
        h,
        |cv| {
            for (k, row) in rows.iter().enumerate() {
                cv.text(
                    row.x as isize,
                    k as isize,
                    &row.text,
                    if row.bold { Pen::Title } else { Pen::Text },
                );
            }
        },
        |_r| {},
        |g, _ink| {
            for (k, row) in rows.iter().enumerate() {
                g.text(row.x as isize, k as isize, &row.text, style(row.bold));
            }
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parsed(src: &str) -> Diagram {
        parse(src).expect("путь разобран")
    }

    #[test]
    fn sections_tasks_scores_people() {
        let d = parsed(
            "journey\n  title Мой день\n  section На работу\n  Чай: 5: Я\n  Работать: 1: Я, Кот\n",
        );
        assert_eq!(d.title.as_deref(), Some("Мой день"));
        assert_eq!(d.sections.len(), 1);
        assert_eq!(d.sections[0].name, "На работу");
        assert_eq!(d.sections[0].tasks.len(), 2);
        let t = &d.sections[0].tasks[1];
        assert_eq!(t.name, "Работать");
        assert_eq!(t.score, 1);
        assert_eq!(t.people, ["Я", "Кот"]);
    }

    #[test]
    fn broken_source() {
        // оценка вне диапазона
        assert!(parse("journey\n  Задача: 6: Я\n").is_none());
        assert!(parse("journey\n  Задача: 0: Я\n").is_none());
        // оценка не число
        assert!(parse("journey\n  Задача: много: Я\n").is_none());
        // нет участников — допустимо? у mermaid список обязателен
        assert!(parse("journey\n  Задача: 3\n").is_none());
        // секция без имени
        assert!(parse("journey\n  section\n  Задача: 3: Я\n").is_none());
        // не то и пусто
        assert!(parse("timeline\n  2002 : x\n").is_none());
        assert!(parse("journey\n").unwrap().sections.is_empty());
    }

    #[test]
    fn drawn_with_scores() {
        let d = parsed(
            "journey\n  title Мой день\n  section На работу\n  Чай: 5: Я\n  Работать: 1: Я, Кот\n",
        );
        let out = draw(&d, 60, layout::Look::Lines, false).expect("нарисован");
        let Output::Rows(picture) = out else {
            panic!("знаковый путь");
        };
        let text: String = picture
            .iter()
            .map(|r| r.iter().map(|(_, t)| t.as_str()).collect::<String>())
            .collect::<Vec<_>>()
            .join("\n");
        for label in [
            "Мой день",
            "На работу",
            "Чай",
            "Работать",
            "●●●●●",
            "●○○○○",
            "Я, Кот",
        ] {
            assert!(text.contains(label), "{label}: {text}");
        }
    }

    #[test]
    fn too_wide_is_source() {
        let d = parsed(
            "journey\n  section С\n  Очень длинное название задачи с участниками: 3: А, Б, В\n",
        );
        assert!(draw(&d, 30, layout::Look::Lines, false).is_none());
    }
}
