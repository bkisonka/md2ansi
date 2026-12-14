//! Санки (`sankey`, старое имя `sankey-beta`): потоки «источник → приёмник»
//! с весом — списком строк CSV. В терминале поток — строка
//! `источник ─▶ приёмник` с полосой пропорционально весу.
//!
//! Формат CSV: `источник,приёмник,вес` — метки с запятой в кавычках,
//! пустые строки разделяют секции (пропускаются), `%%` — комментарии.
//! Вес неположительный или не число — исходник.

use super::canvas::Pen;
use super::label::clean_label;
use super::layout::{self, Output};
use crate::ansi::Style;
use crate::width::{fit_to_width, str_width};

/// пределы: что больше — исходник
const MAX_FLOWS: usize = 100;
const MAX_CELLS: usize = 120_000;
const MARGIN: usize = 1;
/// ширина полосы веса
const BAR_W: usize = 24;

struct Flow {
    from: String,
    to: String,
    value: f64,
}

pub(crate) struct Diagram {
    flows: Vec<Flow>,
    max: f64,
}

pub(crate) fn parse(src: &str) -> Option<Diagram> {
    let mut flows = Vec::new();
    let mut headed = false;
    let mut max = 0f64;
    for line in src.lines() {
        let raw = line.trim();
        if raw.is_empty() || raw.starts_with("%%") {
            continue;
        }
        if !headed {
            if !raw.eq_ignore_ascii_case("sankey") {
                return None;
            }
            headed = true;
            continue;
        }
        // CSV: источник,приёмник,вес; метки в кавычках с запятыми внутри
        let parts = split_csv(raw)?;
        if parts.len() != 3 {
            return None;
        }
        let from = clean_label(&parts[0]);
        let to = clean_label(&parts[1]);
        if from.is_empty() || to.is_empty() {
            return None;
        }
        let value: f64 = parts[2].trim().parse().ok()?;
        if value <= 0.0 || !value.is_finite() {
            return None;
        }
        if flows.len() >= MAX_FLOWS {
            return None;
        }
        max = max.max(value);
        flows.push(Flow { from, to, value });
    }
    // пустой санки разбирается — его отбросит раскладка
    if !headed {
        return None;
    }
    Some(Diagram { flows, max })
}

/// CSV-строка с поддержкой кавычек: `"текст, с запятой",два,3`
fn split_csv(line: &str) -> Option<Vec<String>> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut in_quotes = false;
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '"' => {
                // двойная кавычка внутри — экранированная кавычка
                if chars.peek() == Some(&'"') {
                    chars.next();
                    cur.push('"');
                } else {
                    in_quotes = !in_quotes;
                }
            }
            ',' if !in_quotes => {
                out.push(cur.clone());
                cur.clear();
            }
            _ => cur.push(c),
        }
    }
    if in_quotes {
        return None;
    }
    out.push(cur);
    Some(out)
}

/// строка рисунка
struct Row {
    text: String,
}

fn layout_of(d: &Diagram, width: usize) -> Vec<Row> {
    // колонка источника — самая длинная метка, обрезанная
    let mut src_w = 0usize;
    for f in &d.flows {
        src_w = src_w.max(str_width(&f.from));
    }
    let src_w = src_w.min(20) + 1;
    let mut rows = Vec::new();
    for f in &d.flows {
        let bar = (f.value / d.max * BAR_W as f64).round() as usize;
        let from = fit_to_width(&f.from, src_w - 1);
        let pad = " ".repeat(src_w.saturating_sub(str_width(&from)));
        let to = fit_to_width(&f.to, 20);
        let to_pad = " ".repeat(20usize.saturating_sub(str_width(&to)));
        rows.push(Row {
            text: format!("{from}{pad}━▶ {to}{to_pad} {}", "━".repeat(bar.max(1)),),
        });
    }
    let _ = width;
    rows
}

pub(crate) fn draw(d: &Diagram, width: usize, look: layout::Look<'_>) -> Option<Output> {
    let rows = layout_of(d, width);
    let w = MARGIN + rows.iter().map(|r| str_width(&r.text)).max().unwrap_or(0) + MARGIN;
    let h = rows.len();
    if w > width || h == 0 {
        return None;
    }
    let brief = super::surface::brief(look, MAX_CELLS);
    let plain = Style::default();
    brief.draw(
        w,
        h,
        |cv| {
            for (k, row) in rows.iter().enumerate() {
                cv.text(MARGIN as isize, k as isize, &row.text, Pen::Text);
            }
        },
        |_r| {},
        |g, _ink| {
            for (k, row) in rows.iter().enumerate() {
                g.text(MARGIN as isize, k as isize, &row.text, plain);
            }
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parsed(src: &str) -> Diagram {
        parse(src).expect("санки разобраны")
    }

    #[test]
    fn flows_and_max() {
        let d = parsed(
            "sankey\n\n%% комментарий\nЭнергосеть,Промышленность,342\nЭнергосеть,Потери,56\n",
        );
        assert_eq!(d.flows.len(), 2);
        assert_eq!(d.flows[0].from, "Энергосеть");
        assert_eq!(d.flows[0].to, "Промышленность");
        assert_eq!(d.max, 342.0);
    }

    #[test]
    fn quoted_labels_with_commas() {
        let d = parsed("sankey\n  \"Обогрев и свет, дома\",Потери,10\n");
        assert_eq!(d.flows[0].from, "Обогрев и свет, дома");
    }

    #[test]
    fn broken_source() {
        // не три колонки
        assert!(parse("sankey\n  A,B\n").is_none());
        // вес не число
        assert!(parse("sankey\n  A,B,много\n").is_none());
        // вес неположительный
        assert!(parse("sankey\n  A,B,0\n").is_none());
        assert!(parse("sankey\n  A,B,-3\n").is_none());
        // незакрытая кавычка
        assert!(parse("sankey\n  \"A,B,5\n").is_none());
        // не то и пусто
        assert!(parse("pie\n  \"A\" : 1\n").is_none());
        assert!(parse("sankey\n").unwrap().flows.is_empty());
    }

    #[test]
    fn drawn_with_flow_bars() {
        let d = parsed("sankey\n  Сеть,Завод,342\n  Сеть,Потери,56\n");
        let out = draw(&d, 70, layout::Look::Lines).expect("нарисован");
        let Output::Rows(picture) = out else {
            panic!("знаковый путь");
        };
        let text: String = picture
            .iter()
            .map(|r| r.iter().map(|(_, t)| t.as_str()).collect::<String>())
            .collect::<Vec<_>>()
            .join("\n");
        for label in ["Сеть", "Завод", "Потери", "━▶"] {
            assert!(text.contains(label), "{label}: {text}");
        }
    }

    #[test]
    fn too_wide_is_source() {
        let d = parsed("sankey\n  Очень длинное имя источника сети,Приёмник,5\n");
        assert!(draw(&d, 40, layout::Look::Lines).is_none());
    }
}
