//! Круговая диаграмма (`pie`): доли — горизонтальными полосами на общую
//! шкалу с процентами; у mermaid она круговая, в терминале пропорции
//! читаются по длине полос.
//!
//! Строгий разбор: `"Метка" : значение` — метка в кавычках, значение
//! положительное число; иначе — исходник. `showData` принимается (значения
//! и так рисуются), `title` — жирным.

use super::canvas::Pen;
use super::label::clean_label;
use super::layout::{self, Output};
use crate::ansi::Style;
use crate::width::{fit_to_width, str_width};

/// пределы: что больше — исходник
const MAX_SLICES: usize = 50;
const MAX_CELLS: usize = 120_000;
/// ширина шкалы долей
const BAR_W: usize = 28;
const MARGIN: usize = 2;

struct Slice {
    label: String,
    value: f64,
}

pub(crate) struct Diagram {
    title: Option<String>,
    slices: Vec<Slice>,
    total: f64,
}

pub(crate) fn parse(src: &str) -> Option<Diagram> {
    let mut title = None;
    let mut slices = Vec::new();
    let mut headed = false;
    for line in src.lines() {
        let raw = line.trim();
        if raw.is_empty() || raw.starts_with("%%") {
            continue;
        }
        if !headed {
            // `pie` с необязательным `showData`
            let word: String = raw.chars().take(3).collect();
            if !word.eq_ignore_ascii_case("pie") {
                return None;
            }
            let rest = raw[3..].trim();
            if !rest.is_empty() && !rest.eq_ignore_ascii_case("showdata") {
                return None;
            }
            headed = true;
            continue;
        }
        if raw.eq_ignore_ascii_case("showdata") {
            continue;
        }
        if let Some(rest) = raw
            .strip_prefix("title ")
            .or_else(|| raw.strip_prefix("title\t"))
        {
            title = Some(clean_label(rest.trim()));
            continue;
        }
        // `"Метка" : значение`: метка может содержать двоеточие —
        // пара режется по ПОСЛЕДНЕМУ двоеточию строки
        let (label, value) = raw.rsplit_once(':')?;
        let label = label.trim();
        let label = label.strip_prefix('"')?.strip_suffix('"')?;
        let label = clean_label(label);
        if label.is_empty() {
            return None;
        }
        let value: f64 = value.trim().parse().ok()?;
        if value <= 0.0 || !value.is_finite() {
            return None;
        }
        if slices.len() >= MAX_SLICES {
            return None;
        }
        slices.push(Slice { label, value });
    }
    // пустой пирог разбирается — его отбросит раскладка
    if !headed {
        return None;
    }
    let total: f64 = slices.iter().map(|s| s.value).sum();
    Some(Diagram {
        title,
        slices,
        total,
    })
}

/// число без хвостовых нулей: `80`, `16.67`; малые значения — со значащими
/// цифрами или в научной записи: 0.001 — не «0»
fn fmt_num(v: f64) -> String {
    if v != 0.0 && v.abs() < 0.01 {
        let s = format!("{v:e}");
        return s;
    }
    let s = format!("{v:.2}");
    let s = s.trim_end_matches('0').trim_end_matches('.');
    s.to_string()
}

/// строка рисунка: (текст, жирный)
struct Row {
    text: String,
    bold: bool,
}

fn layout_of(d: &Diagram) -> Vec<Row> {
    let mut rows = Vec::new();
    if let Some(title) = &d.title {
        rows.push(Row {
            text: title.clone(),
            bold: true,
        });
    }
    for s in &d.slices {
        let share = s.value / d.total;
        let bar = (share * BAR_W as f64).round() as usize;
        let pct = (share * 100.0).round() as u64;
        let label = fit_to_width(&s.label, 18);
        let pad = " ".repeat(18usize.saturating_sub(str_width(&label)));
        rows.push(Row {
            text: format!(
                "{label}{pad}{0} {1} ({pct}%)",
                "█".repeat(bar.max(1)),
                fmt_num(s.value)
            ),
            bold: false,
        });
    }
    rows
}

pub(crate) fn draw(d: &Diagram, width: usize, look: layout::Look<'_>) -> Option<Output> {
    let rows = layout_of(d);
    let w = MARGIN + rows.iter().map(|r| str_width(&r.text)).max().unwrap_or(0) + MARGIN;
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
                    MARGIN as isize,
                    k as isize,
                    &row.text,
                    if row.bold { Pen::Title } else { Pen::Text },
                );
            }
        },
        |_r| {},
        |g, _ink| {
            for (k, row) in rows.iter().enumerate() {
                g.text(MARGIN as isize, k as isize, &row.text, style(row.bold));
            }
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parsed(src: &str) -> Diagram {
        parse(src).expect("пирог разобран")
    }

    #[test]
    fn slices_and_total() {
        let d = parsed(
            "pie showData\n  title Питомцы\n  \"Собаки\" : 386\n  \"Кошки\" : 85\n  \"Крысы\" : 15\n",
        );
        assert_eq!(d.title.as_deref(), Some("Питомцы"));
        assert_eq!(d.slices.len(), 3);
        assert_eq!(fmt_num(d.total), "486");
    }

    #[test]
    fn broken_source() {
        // метка без кавычек
        assert!(parse("pie\n  Собаки : 386\n").is_none());
        // нулевое и отрицательное
        assert!(parse("pie\n  \"A\" : 0\n").is_none());
        assert!(parse("pie\n  \"A\" : -5\n").is_none());
        // значение не число
        assert!(parse("pie\n  \"A\" : много\n").is_none());
        // не то
        assert!(parse("gantt\n  A : 2024-01-01, 5d\n").is_none());
        // пусто
        assert!(parse("pie\n").unwrap().slices.is_empty());
    }

    #[test]
    fn drawn_with_bars_and_percents() {
        let d = parsed("pie\n  title Питомцы\n  \"Собаки\" : 386\n  \"Кошки\" : 85\n");
        let out = draw(&d, 60, layout::Look::Lines).expect("нарисован");
        let Output::Rows(picture) = out else {
            panic!("знаковый путь");
        };
        let text: String = picture
            .iter()
            .map(|r| r.iter().map(|(_, t)| t.as_str()).collect::<String>())
            .collect::<Vec<_>>()
            .join("\n");
        for label in [
            "Питомцы",
            "Собаки",
            "Кошки",
            "█",
            "(82%)",
            "(18%)",
            "386",
            "85",
        ] {
            assert!(text.contains(label), "{label}: {text}");
        }
    }

    #[test]
    fn too_wide_is_source() {
        let d = parsed("pie\n  \"Очень длинная метка доли, которая не влезает\" : 5\n");
        assert!(draw(&d, 30, layout::Look::Lines).is_none());
    }
}
