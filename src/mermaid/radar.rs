//! Лепестковая диаграмма (`radar-beta`): оси — строки таблицы, кривые —
//! колонки значений с полосами. У mermaid это многоугольник; в терминале
//! таблица читает те же значения по осям.
//!
//! Разбор строгий: `axis id["Подпись"]`, `curve id["Имя"]{v1, v2}` — число
//! значений кривой должно совпадать с числом осей; иначе исходник.
//! Опции `max`/`min`/`graticule`/`ticks`/`showLegend` принимаются; форма
//! сетки (круг/полигон) не рисуется. Кривая может быть и без блока имени —
//! имя берётся из слова перед `{`.

use std::collections::HashMap;

use super::canvas::Pen;
use super::label::clean_label;
use super::layout::{self, Output};
use crate::ansi::Style;
use crate::width::{fit_to_width, str_width};

/// пределы: что больше — исходник
const MAX_AXES: usize = 20;
const MAX_CURVES: usize = 10;
const MAX_CELLS: usize = 120_000;
const MARGIN: usize = 2;
const BAR: usize = 8;
const NAME_W: usize = 12;
/// колонка кривой в шапке и в строках значений: пробел + номер (6) +
/// пробел + полоса (BAR)
const COL_W: usize = 6 + BAR + 2;

struct Curve {
    name: String,
    values: Vec<f64>,
}

pub(crate) struct Diagram {
    title: Option<String>,
    axes: Vec<String>,
    curves: Vec<Curve>,
    max: Option<f64>,
    min: Option<f64>,
}

/// строка начинается с ключевого слова и пробела — остаток
fn kw_value<'a>(raw: &'a str, kw: &str) -> Option<&'a str> {
    let mut head = raw.chars().take(kw.len()).collect::<String>();
    head.make_ascii_lowercase();
    let mut kw_lc = kw.to_string();
    kw_lc.make_ascii_lowercase();
    if head == kw_lc && raw[head.len()..].starts_with(' ') {
        Some(&raw[head.len()..])
    } else {
        None
    }
}

pub(crate) fn parse(src: &str) -> Option<Diagram> {
    let mut title = None;
    let mut axes: Vec<String> = Vec::new();
    let mut axis_ids: Vec<String> = Vec::new();
    let mut curves: Vec<Curve> = Vec::new();
    let mut max = None;
    let mut min = None;
    let mut headed = false;
    for line in src.lines() {
        let raw = line.trim();
        if raw.is_empty() || raw.starts_with("%%") {
            continue;
        }
        if !headed {
            if !raw.eq_ignore_ascii_case("radar-beta") {
                return None;
            }
            headed = true;
            continue;
        }
        if let Some(rest) = kw_value(raw, "title") {
            title = Some(clean_label(rest.trim().trim_matches('"')));
            continue;
        }
        if let Some(rest) = kw_value(raw, "max") {
            max = Some(rest.trim().parse().ok()?);
            continue;
        }
        if let Some(rest) = kw_value(raw, "min") {
            min = Some(rest.trim().parse().ok()?);
            continue;
        }
        if kw_value(raw, "graticule").is_some()
            || kw_value(raw, "ticks").is_some()
            || kw_value(raw, "showLegend").is_some()
        {
            continue;
        }
        if let Some(rest) = kw_value(raw, "axis") {
            // `axis a["Еда"], b["Сервис"]` — id и подпись в кавычках
            for part in rest.split(',') {
                let part = part.trim();
                // подпись в кавычках `["Еда"]` и без — `axis food[Еда]`
                // (README обещает обе); галерея использует форму без кавычек
                let (open, close): (usize, usize) = if let Some(o) = part.find("[\"") {
                    let c = part[o + 2..].find("\"]")?;
                    (o, o + 2 + c + 2)
                } else {
                    let o = part.find('[')?;
                    let c = part[o + 1..].find(']')?;
                    (o, o + 1 + c + 1)
                };
                let inner = &part[open + 1..close - 1];
                let label = clean_label(inner.trim().trim_matches('"'));
                if label.is_empty() {
                    return None;
                }
                let id = clean_label(part[..open].trim());
                if id.is_empty() {
                    return None;
                }
                if axes.len() >= MAX_AXES {
                    return None;
                }
                axes.push(label);
                axis_ids.push(id);
            }
            continue;
        }
        if let Some(rest) = kw_value(raw, "curve") {
            // `curve a["Имя"]{v1, v2}` или `curve a{axis: v, …}` — имя из
            // слова перед скобкой
            let brace = rest.find('{')?;
            let head = rest[..brace].trim();
            let name = match head.find("[\"") {
                Some(open) => {
                    let tail = &head[open + 2..];
                    let close = tail.find("\"]")?;
                    clean_label(&tail[..close])
                }
                None => clean_label(head),
            };
            if name.is_empty() {
                return None;
            }
            let inner = rest[brace..].strip_prefix('{')?.strip_suffix('}')?;
            // значения списком или парами `ось: значение`
            let mut values = Vec::new();
            if inner.contains(':') {
                let mut by_id = HashMap::new();
                for part in inner.split(',') {
                    let (k, v) = part.split_once(':')?;
                    by_id.insert(clean_label(k.trim()), v.trim().parse().ok()?);
                }
                for id in &axis_ids {
                    values.push(*by_id.get(id)?);
                }
            } else {
                for v in inner.split(',') {
                    values.push(v.trim().parse().ok()?);
                }
            }
            if curves.len() >= MAX_CURVES {
                return None;
            }
            curves.push(Curve { name, values });
            continue;
        }
        // незнакомая строка — исходник
        return None;
    }
    if !headed || axes.is_empty() || curves.is_empty() {
        return None;
    }
    for c in &curves {
        if c.values.len() != axes.len() {
            return None;
        }
    }
    Some(Diagram {
        title,
        axes,
        curves,
        max,
        min,
    })
}

/// число без хвостовых нулей
fn fmt_num(v: f64) -> String {
    let s = format!("{v:.2}");
    s.trim_end_matches('0').trim_end_matches('.').to_string()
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
    // шапка: имена кривых над их колонками значений — у обеих строк одна
    // ширина колонки, иначе заголовок стоял не над своей полосой (D16)
    let mut header = " ".repeat(NAME_W);
    for c in &d.curves {
        header.push_str(&format!("{:>w$}", fit_to_width(&c.name, COL_W), w = COL_W));
    }
    rows.push(Row {
        text: header,
        bold: true,
    });
    // максимум шкалы: заданный или по данным
    let mut scale_max = d.max.unwrap_or(0.0);
    if scale_max == 0.0 {
        for c in &d.curves {
            for v in &c.values {
                scale_max = scale_max.max(*v);
            }
        }
    }
    let scale_min = d.min.unwrap_or(0.0);
    let span = (scale_max - scale_min).max(1e-9);
    // строка на ось: имя, полоса значений каждой кривой
    for (i, axis) in d.axes.iter().enumerate() {
        let mut line = format!("{:<NAME_W$}", fit_to_width(axis, NAME_W - 1));
        for c in &d.curves {
            let v = c.values[i];
            let share = ((v - scale_min) / span).clamp(0.0, 1.0);
            let filled = (share * BAR as f64).round() as usize;
            let bar = format!("{}{}", "█".repeat(filled), "░".repeat(BAR - filled));
            line.push_str(&format!(" {:>6} {bar}", fmt_num(v)));
        }
        rows.push(Row {
            text: line,
            bold: false,
        });
    }
    rows.push(Row {
        text: format!(
            "{:<NAME_W$} шкала: {}..{}",
            "",
            fmt_num(scale_min),
            fmt_num(scale_max)
        ),
        bold: false,
    });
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
        parse(src).expect("радар разобран")
    }

    #[test]
    fn axes_curves_max() {
        let d = parsed(
            "radar-beta\n  title Рестораны\n  axis food[\"Еда\"], service[\"Сервис\"]\n  curve a[\"Ресторан А\"]{4, 3}\n  curve b[\"Ресторан Б\"]{3, 4}\n  max 5\n  min 0\n",
        );
        assert_eq!(d.title.as_deref(), Some("Рестораны"));
        assert_eq!(d.axes, ["Еда", "Сервис"]);
        assert_eq!(d.curves.len(), 2);
        assert_eq!(d.curves[0].values, [4.0, 3.0]);
        assert_eq!(d.max, Some(5.0));
        assert_eq!(d.min, Some(0.0));
    }

    #[test]
    fn key_value_form() {
        let d = parsed("radar-beta\n  axis a[\"Еда\"], b[\"Сервис\"]\n  curve c{b: 4, a: 2}\n");
        assert_eq!(d.curves[0].values, [2.0, 4.0]);
    }

    #[test]
    fn broken_source() {
        // число значений не по числу осей
        assert!(
            parse("radar-beta\n  axis a[\"Еда\"], b[\"Сервис\"]\n  curve c{1, 2, 3}\n").is_none()
        );
        // пара по неизвестной оси
        assert!(parse("radar-beta\n  axis a[\"Еда\"]\n  curve c{нет: 1}\n").is_none());
        // ось без подписи в кавычках
        assert!(parse("radar-beta\n  axis a[Еда]\n").is_none());
        // незакрытая фигурная
        assert!(parse("radar-beta\n  axis a[\"Еда\"]\n  curve c{1\n").is_none());
        // не то
        assert!(parse("pie\n  \"A\" : 1\n").is_none());
    }

    #[test]
    fn drawn_as_table() {
        let d = parsed(
            "radar-beta\n  title Рестораны\n  axis food[\"Еда\"], service[\"Сервис\"]\n  curve a[\"А\"]{4, 3}\n  curve b[\"Б\"]{3, 4}\n  max 5\n",
        );
        let out = draw(&d, 60, layout::Look::Lines).expect("нарисован");
        let Output::Rows(picture) = out else {
            panic!("знаковый путь");
        };
        let text: String = picture
            .iter()
            .map(|r| r.iter().map(|(_, t)| t.as_str()).collect::<String>())
            .collect::<Vec<_>>()
            .join("\n");
        for label in ["Рестораны", "Еда", "Сервис", "█", "░", "4", "3"] {
            assert!(text.contains(label), "{label}: {text}");
        }
    }

    #[test]
    fn too_wide_is_source() {
        let d = parsed(
            "radar-beta\n  axis оченьдлинноеслово[\"Очень длинная подпись оси для ширины\"]\n  curve c[\"Кривая с длинным именем\"]{3}\n",
        );
        assert!(draw(&d, 24, layout::Look::Lines).is_none());
    }

    /// заголовки кривых стоят над своими колонками значений: одна ширина
    /// колонки в шапке и в строках осей (D16)
    #[test]
    fn header_over_its_own_column() {
        let d = parsed(
            "radar-beta\n  axis x[\"X\"], y[\"Y\"]\n  curve A{1, 2}\n  curve B{2, 3}\n  curve C{3, 4}\n  curve D{4, 5}\n  max 5\n",
        );
        let out = draw(&d, 120, layout::Look::Lines).expect("нарисован");
        let Output::Rows(picture) = out else {
            panic!("знаковый путь");
        };
        let rows: Vec<String> = picture
            .iter()
            .map(|r| r.iter().map(|(_, t)| t.as_str()).collect())
            .collect();
        // заголовка нет: шапка и строка первой оси
        let header = &rows[0];
        let values = &rows[1];
        // правый край имени кривой = правый край её полосы, в ЭКРАННЫХ
        // клетках: полосные глифы многобайтовые
        let mut name_ends = Vec::new();
        for name in ["A", "B", "C", "D"] {
            let p = header.find(name).expect("имя в шапке") + name.len();
            name_ends.push(str_width(&header[..p]));
        }
        // полосы: непрерывные ряды █/░ длиной BAR
        let mut bar_ends = Vec::new();
        let (mut run, mut end) = (0usize, 0usize);
        for (i, ch) in values.char_indices() {
            if ch == '█' || ch == '░' {
                run += 1;
                end = i + ch.len_utf8();
            } else {
                if run == BAR {
                    bar_ends.push(str_width(&values[..end]));
                }
                run = 0;
            }
        }
        if run == BAR {
            bar_ends.push(str_width(&values[..end]));
        }
        assert_eq!(bar_ends.len(), 4, "полосы: {values:?}");
        assert_eq!(name_ends, bar_ends, "шапка над своими колонками");
    }
}
