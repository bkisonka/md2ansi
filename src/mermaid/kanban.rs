//! Канбан-доска (`kanban`): колонки — заголовки, карточки — списком под
//! колонкой (в терминале доска вертикальна: колонка за колонкой).
//!
//! Метаданные `@{ ... }` читаются: приоритет — в скобках после текста,
//! тикет — `#номер`, исполнитель — `@имя`; неизвестные ключи или неверное
//! значение приоритета — исходник.

use super::canvas::Pen;
use super::label::clean_label;
use super::layout::{self, Output};
use crate::ansi::Style;
use crate::width::str_width;

/// пределы: что больше — исходник
const MAX_CARDS: usize = 200;
const MAX_CELLS: usize = 120_000;
const MARGIN: usize = 2;

struct Task {
    text: String,
    note: Option<String>,
}

struct Column {
    name: String,
    tasks: Vec<Task>,
}

pub(crate) struct Diagram {
    columns: Vec<Column>,
}

pub(crate) fn parse(src: &str) -> Option<Diagram> {
    let mut columns: Vec<Column> = Vec::new();
    let mut headed = false;
    let mut cards = 0usize;
    // отступ первой строки — база: колонка на базе, карточки глубже
    let mut base: Option<usize> = None;
    for line in src.lines() {
        let t = line.trim_end();
        let raw = t.trim();
        if raw.is_empty() || raw.starts_with("%%") {
            continue;
        }
        if !headed {
            if !raw.eq_ignore_ascii_case("kanban") {
                return None;
            }
            headed = true;
            continue;
        }
        // отступ отличает карточки от колонок (относительно первой строки)
        let indent = t.len() - t.trim_start().len();
        let base = *base.get_or_insert(indent);
        if indent < base {
            return None;
        }
        let depth = indent - base;
        #[cfg(test)]
        eprintln!("[kanban line] depth={} raw={:?}", depth, raw);
        // колонка: `id[Заголовок]`; карточка — то же с отступом
        let open = raw.find('[')?;
        if !raw.ends_with(']') && !raw.contains("@{") {
            return None;
        }
        let id_part = &raw[..open];
        if id_part.is_empty() || !id_part.chars().all(|c| c.is_alphanumeric() || c == '_') {
            return None;
        }
        let rest = &raw[open + 1..];
        // метаданные `@{ … }` после текста; без них — закрывающая скобка
        let (body, meta) = match rest.rfind("@{") {
            Some(i) => (
                rest[..i].trim_end().trim_end_matches(']'),
                Some(&rest[i + 2..]),
            ),
            None => (rest.strip_suffix(']')?, None),
        };
        let text = clean_label(body);
        if text.is_empty() {
            return None;
        }
        // метаданные без закрывающей скобки или с плохим значением — исходник
        let note = match meta {
            Some(m) if !m.ends_with('}') => return None,
            Some(m) => Some(parse_note(m.trim_end_matches('}'))?),
            None => None,
        };
        if depth == 0 {
            // колонка
            if columns.len() >= MAX_CARDS {
                return None;
            }
            columns.push(Column {
                name: text,
                tasks: Vec::new(),
            });
        } else {
            let last = columns.last_mut()?;
            if cards >= MAX_CARDS {
                return None;
            }
            cards += 1;
            last.tasks.push(Task { text, note });
        }
    }
    if !headed {
        return None;
    }
    // пустая доска разбирается — её отбросит раскладка
    Some(Diagram { columns })
}

/// `ключ: значение, ключ: значение` → заметка карточки; неизвестный ключ или
/// неверный приоритет — None
fn parse_note(meta: &str) -> Option<String> {
    let mut parts: Vec<String> = Vec::new();
    for pair in meta.split(',') {
        let (key, value) = pair.split_once(':')?;
        let key = key.trim();
        let value = value.trim().trim_matches('\'').trim_matches('"');
        match key {
            "priority" => {
                let p = match value {
                    "Very High" => "Very High",
                    "High" => "High",
                    "Low" => "Low",
                    "Very Low" => "Very Low",
                    _ => return None,
                };
                parts.push(p.to_string());
            }
            "ticket" => parts.push(format!("#{value}")),
            "assigned" => parts.push(format!("@{value}")),
            _ => return None,
        }
    }
    if parts.is_empty() {
        None
    } else {
        Some(parts.join(" · "))
    }
}

pub(crate) fn draw(d: &Diagram, width: usize, look: layout::Look<'_>) -> Option<Output> {
    let mut rows: Vec<(usize, String, bool)> = Vec::new();
    for col in &d.columns {
        rows.push((MARGIN, col.name.clone(), true));
        for task in &col.tasks {
            let mut text = format!("  · {}", task.text);
            if let Some(note) = &task.note {
                text.push_str(&format!(" — {note}"));
            }
            rows.push((MARGIN + 2, text, false));
        }
    }
    let w = MARGIN
        + rows
            .iter()
            .map(|(x, t, _)| x + str_width(t))
            .max()
            .unwrap_or(0)
        + MARGIN;
    let h = rows.len();
    if w > width || h == 0 {
        return None;
    }
    let brief = super::surface::brief(look, MAX_CELLS);
    brief.draw(
        w,
        h,
        |cv| {
            for (k, (x, text, bold)) in rows.iter().enumerate() {
                cv.text(
                    *x as isize,
                    k as isize,
                    text,
                    if *bold { Pen::Title } else { Pen::Text },
                );
            }
        },
        |_r| {},
        |g, _ink| {
            let plain = Style::default();
            let bold = plain.with_bold();
            for (k, (x, text, is_bold)) in rows.iter().enumerate() {
                g.text(
                    *x as isize,
                    k as isize,
                    text,
                    if *is_bold { bold } else { plain },
                );
            }
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parsed(src: &str) -> Diagram {
        parse(src).expect("доска разобрана")
    }

    #[test]
    fn columns_and_cards() {
        let d = parsed(
            "kanban\n  todo[Todo]\n    id1[Написать доку]\n    id2[Ресёрч]\n  done[Done]\n    id3[Фикс]\n",
        );
        assert_eq!(d.columns.len(), 2);
        assert_eq!(d.columns[0].name, "Todo");
        assert_eq!(d.columns[0].tasks.len(), 2);
        assert_eq!(d.columns[0].tasks[0].text, "Написать доку");
        assert_eq!(d.columns[1].tasks[0].text, "Фикс");
    }

    #[test]
    fn metadata() {
        let d = parsed(
            "kanban\n  todo[Todo]\n    id1[Задача]@{ ticket: MC-2038, assigned: 'knsv', priority: 'High' }\n",
        );
        let t = &d.columns[0].tasks[0];
        assert_eq!(t.text, "Задача");
        assert_eq!(t.note.as_deref(), Some("#MC-2038 · @knsv · High"));
    }

    #[test]
    fn broken_source() {
        // неверный приоритет
        assert!(parse("kanban\n  todo[T]\n    id1[З]@{ priority: 'Срочно' }\n").is_none());
        // незакрытая метадата
        assert!(parse("kanban\n  todo[T]\n    id1[З]@{ ticket: MC-1\n").is_none());
        // колонка без скобки
        assert!(parse("kanban\n  Todo\n").is_none());
        // одиночная строка с отступом становится колонкой (база — первая строка)
        // не то
        assert!(parse("timeline\n  2002 : x\n").is_none());
        assert!(parse("kanban\n").unwrap().columns.is_empty());
    }

    #[test]
    fn drawn_as_list() {
        let d = parsed("kanban\n  todo[Todo]\n    id1[Дока]\n  done[Done]\n    id3[Фикс]\n");
        let out = draw(&d, 60, layout::Look::Lines).expect("нарисована");
        let Output::Rows(picture) = out else {
            panic!("знаковый путь");
        };
        let text: String = picture
            .iter()
            .map(|r| r.iter().map(|(_, t)| t.as_str()).collect::<String>())
            .collect::<Vec<_>>()
            .join("\n");
        for label in ["Todo", "Дока", "Done", "Фикс"] {
            assert!(text.contains(label), "{label}: {text}");
        }
    }
}
