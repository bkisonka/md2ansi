//! XY-диаграмма (`xychart`, старое имя `xychart-beta`): столбцы и линии
//! по категориям оси X на поле с осью Y.
//!
//! Разбор строгий: `y-axis` без числового диапазона `мин --> макс` —
//! исходник (шкалу терминал не угадывает). Значения вне диапазона
//! прижимаются к краям. Несколько наборов данных рисуются в одной колонке:
//! столбцы `█`, точки линии `●`. Числовая ось X (диапазон вместо
//! категорий) не поддержана — исходник.

use super::canvas::Pen;
use super::label::clean_label;
use super::layout::{self, Output};
use crate::ansi::Style;
use crate::width::{fit_to_width, str_width};

/// пределы: что больше — исходник
const MAX_CATS: usize = 40;
const MAX_SETS: usize = 10;
const MAX_CELLS: usize = 120_000;
/// размер поля в клетках
const FIELD_W: usize = 40;
const FIELD_H: usize = 12;
const MARGIN: usize = 2;

enum Dataset {
    Bar { values: Vec<f64> },
    Line { values: Vec<f64> },
}

pub(crate) struct Diagram {
    title: Option<String>,
    cats: Vec<String>,
    y_range: (f64, f64),
    sets: Vec<Dataset>,
}

pub(crate) fn parse(src: &str) -> Option<Diagram> {
    let mut title = None;
    let mut cats: Vec<String> = Vec::new();
    let mut cats_numeric = false;
    let mut y_range: Option<(f64, f64)> = None;
    let mut sets: Vec<Dataset> = Vec::new();
    let mut headed = false;
    for line in src.lines() {
        let raw = line.trim();
        if raw.is_empty() || raw.starts_with("%%") {
            continue;
        }
        if !headed {
            let word: String = raw
                .chars()
                .take_while(|c: &char| c.is_alphanumeric() || *c == '-')
                .collect();
            if !(word.eq_ignore_ascii_case("xychart") || word.eq_ignore_ascii_case("xychart-beta"))
            {
                return None;
            }
            let rest = raw[word.len()..].trim();
            if !rest.is_empty() && !rest.eq_ignore_ascii_case("horizontal") {
                return None;
            }
            headed = true;
            continue;
        }
        // `title "текст"` — кавычки обязательны у mermaid, терпим и без
        if let Some(rest) = raw.strip_prefix("title") {
            let rest = rest.trim();
            let rest = rest.strip_prefix('"').unwrap_or(rest);
            let rest = rest.strip_suffix('"').unwrap_or(rest);
            title = Some(clean_label(rest));
            continue;
        }
        if let Some(rest) = raw.strip_prefix("x-axis") {
            let rest = rest.trim();
            // категории: [jan, feb] или числовой диапазон "мин" 0 --> 100
            if let Some((labels, range)) = rest.split_once("-->") {
                let _ = labels;
                let _: f64 = range.trim().parse().ok()?;
                cats_numeric = true;
            } else {
                let inner = strip_brackets(rest)?;
                // запятые только вне кавычек: «Q1, US» — одна категория (D13)
                for c in split_outside_quotes(inner)? {
                    let c = clean_label(c.trim());
                    if c.is_empty() {
                        return None;
                    }
                    cats.push(c);
                }
            }
            continue;
        }
        if let Some(rest) = raw.strip_prefix("y-axis") {
            let rest = rest.trim();
            // `"подпись" мин --> макс` или `мин --> макс`
            let body = match rest.strip_prefix('"').and_then(|r| r.split_once('"')) {
                Some((_, tail)) => tail.trim().to_string(),
                None => rest.to_string(),
            };
            let (min, max) = body.split_once("-->")?;
            let min: f64 = min.trim().parse().ok()?;
            let max: f64 = max.trim().parse().ok()?;
            if max <= min {
                return None;
            }
            y_range = Some((min, max));
            continue;
        }
        if let Some(rest) = raw.strip_prefix("bar").or_else(|| raw.strip_prefix("line")) {
            let is_line = raw.to_lowercase().starts_with("line");
            let rest = rest.trim();
            // необязательное имя в кавычках, потом `[v1, v2, …]`
            let body = match rest.strip_prefix('"').and_then(|r| r.split_once('"')) {
                Some((_, tail)) => tail.trim(),
                None => rest,
            };
            let inner = strip_brackets(body)?;
            let mut values = Vec::new();
            for v in inner.split(',') {
                let v = v.trim();
                // подписи точек (`25 "Launch"`) не рисуются
                let v = v.split_whitespace().next()?;
                let value: f64 = v.parse().ok()?;
                if !value.is_finite() {
                    return None;
                }
                values.push(value);
            }
            if values.is_empty() || sets.len() >= MAX_SETS {
                return None;
            }
            sets.push(if is_line {
                Dataset::Line { values }
            } else {
                Dataset::Bar { values }
            });
            continue;
        }
        // showDataLabel и прочее — пропустить
    }
    // пустой график разбирается — его отбросит раскладка
    if !headed {
        return None;
    }
    // шкала обязательна (README): терминал не угадывает диапазон —
    // раньше без `y-axis` отрицательные значения прижимались к нулю (D13)
    let (y_min, y_max) = y_range?;
    let need = sets
        .iter()
        .map(|s| match s {
            Dataset::Bar { values, .. } | Dataset::Line { values, .. } => values.len(),
        })
        .max()
        .unwrap_or(0);
    // числовая ось X: категории — индексы, если меток нет
    if cats_numeric || cats.is_empty() {
        for i in 0..need {
            cats.push(i.to_string());
        }
    } else if !sets.is_empty() && cats.len() != need {
        // категории заданы явно, а длина данных другая — исходник (D13)
        return None;
    }
    if cats.len() > MAX_CATS {
        return None;
    }
    Some(Diagram {
        title,
        cats,
        y_range: (y_min, y_max),
        sets,
    })
}

/// куски по запятым вне кавычек; незакрытая кавычка — None
fn split_outside_quotes(inner: &str) -> Option<Vec<String>> {
    let mut parts = Vec::new();
    let mut cur = String::new();
    let mut quote = false;
    for c in inner.chars() {
        match c {
            '"' => {
                quote = !quote;
                cur.push(c);
            }
            ',' if !quote => parts.push(std::mem::take(&mut cur)),
            _ => cur.push(c),
        }
    }
    if quote {
        return None;
    }
    parts.push(cur);
    Some(parts)
}

/// `[…]` → внутри скобок
fn strip_brackets(rest: &str) -> Option<&str> {
    let rest = rest.trim();
    rest.strip_prefix('[')?.strip_suffix(']')
}

pub(crate) fn draw(d: &Diagram, width: usize, look: layout::Look<'_>) -> Option<Output> {
    let slots = d.cats.len();
    let slot_w = (FIELD_W / slots.max(1)).max(2);
    let field_w = slot_w * slots;
    // серий может быть несколько: слот категории делится между ними, у
    // каждой — свой подслот. Раньше все серии рисовались в одних клетках,
    // и вторая серия терялась за первой (или читалась как фиктивный максимум)
    let series_n = d.sets.len().max(1);
    let sub_w = (slot_w / series_n).max(1);
    // слева — клетки под подписи шкалы Y, не входящие в поле данных:
    // раньше длинная подпись налезала на границу и резалась (D13)
    let lab_min = fmt_short(d.y_range.0);
    let lab_max = fmt_short(d.y_range.1);
    let axis_w = str_width(&lab_min).max(str_width(&lab_max)) + 1;
    let field_x = MARGIN + axis_w;
    // полная ширина: подписи категорий под полем, поля хватает
    let w = (field_x + FIELD_W + MARGIN + 4)
        .max(field_x + field_w + MARGIN)
        .max(field_x + d.cats.iter().map(|c| str_width(c)).sum::<usize>() + slots + MARGIN)
        + MARGIN;
    // заголовок, поле (высота + границы), строка категорий
    let h = FIELD_H + 3 + usize::from(d.title.is_some());
    if w > width || w.saturating_mul(h) > MAX_CELLS {
        return None;
    }
    let (y_min, y_max) = d.y_range;
    let span = (y_max - y_min).max(1e-9);
    let row_of = |v: f64| {
        // значение → ряд поля: верх — максимум. Вся арифметика в f64:
        // f32 терял единицы младших разрядов, и соседние значения
        // 100000000…100000002 слипались в одну точку (D13)
        ((y_max - v) / span * FIELD_H as f64).round() as isize
    };
    let slot_center = |i: usize| (slot_w * i + slot_w / 2) as isize;
    let brief = super::surface::brief(look, MAX_CELLS);
    let plain = Style::default();
    let bold = plain.with_bold();
    let line_pen = Pen::Line;
    brief.draw(
        w,
        h,
        |cv| {
            let mut y = 0isize;
            if let Some(title) = &d.title {
                cv.text(MARGIN as isize, y, title, Pen::Title);
                y += 1;
            }
            for i in 0..=field_w {
                cv.put((field_x + i) as isize, y, '─', line_pen);
                cv.put(
                    (field_x + i) as isize,
                    y + FIELD_H as isize + 1,
                    '─',
                    line_pen,
                );
            }
            for j in 0..=FIELD_H + 1 {
                let j = j as isize;
                cv.put(field_x as isize, y + j, '│', line_pen);
                cv.put((field_x + field_w) as isize, y + j, '│', line_pen);
            }
            cv.put(field_x as isize, y, '┌', line_pen);
            cv.put((field_x + field_w) as isize, y, '┐', line_pen);
            cv.put(field_x as isize, y + FIELD_H as isize + 1, '└', line_pen);
            cv.put(
                (field_x + field_w) as isize,
                y + FIELD_H as isize + 1,
                '┘',
                line_pen,
            );
            // подписи шкалы справа прижаты к полю, целиком левее границы
            cv.text(
                (field_x - 1 - str_width(&lab_max)) as isize,
                y,
                &lab_max,
                Pen::Text,
            );
            cv.text(
                (field_x - 1 - str_width(&lab_min)) as isize,
                y + FIELD_H as isize,
                &lab_min,
                Pen::Text,
            );
            for (si, s) in d.sets.iter().enumerate() {
                match s {
                    Dataset::Bar { values, .. } => {
                        for (i, v) in values.iter().enumerate() {
                            let base = y + FIELD_H as isize;
                            // столбец — от ряда значения до основания; само
                            // значение 0 оставляет основание пустым
                            let top = y + row_of(*v).clamp(0, FIELD_H as isize) + 1;
                            let x = field_x as isize + (slot_w * i + sub_w * si) as isize + 1;
                            for dy in top..=base {
                                if x <= (field_x + field_w) as isize {
                                    cv.put(x, dy, '█', line_pen);
                                }
                            }
                        }
                    }
                    Dataset::Line { values } => {
                        for (i, v) in values.iter().enumerate() {
                            let x = slot_center(i) + field_x as isize;
                            let py = y + row_of(*v).clamp(0, FIELD_H as isize);
                            cv.put(x, py, '●', line_pen);
                        }
                    }
                }
            }
            for (i, c) in d.cats.iter().enumerate() {
                let x = field_x as isize + (slot_w * i) as isize;
                cv.text(
                    x,
                    y + FIELD_H as isize + 2,
                    &fit_to_width(c, slot_w),
                    Pen::Text,
                );
            }
        },
        |_r| {},
        |g, ink| {
            let line_col = Style::default().with_color(ink.line.0, ink.line.1, ink.line.2);
            let mut y = 0isize;
            if let Some(title) = &d.title {
                g.text(MARGIN as isize, y, title, bold);
                y += 1;
            }
            for i in 0..=field_w {
                g.text((field_x + i) as isize, y, "─", plain);
                g.text((field_x + i) as isize, y + FIELD_H as isize + 1, "─", plain);
            }
            for j in 0..=FIELD_H + 1 {
                let j = j as isize;
                g.text(field_x as isize, y + j, "│", plain);
                g.text((field_x + field_w) as isize, y + j, "│", plain);
            }
            g.text(
                (field_x - 1 - str_width(&lab_max)) as isize,
                y,
                &lab_max,
                plain,
            );
            g.text(
                (field_x - 1 - str_width(&lab_min)) as isize,
                y + FIELD_H as isize,
                &lab_min,
                plain,
            );
            for (si, s) in d.sets.iter().enumerate() {
                match s {
                    Dataset::Bar { values, .. } => {
                        for (i, v) in values.iter().enumerate() {
                            // высота столбца = поле минус ряд значения:
                            // минимум — нулевой столбец, максимум — во всю
                            // высоту; рисуется от основания ВВЕРХ. Раньше
                            // столбец шёл от ряда значения вниз, и цветной
                            // путь выводил данные перевёрнутыми
                            let hgt = (FIELD_H as isize - row_of(*v)).clamp(0, FIELD_H as isize);
                            let base = y + FIELD_H as isize;
                            // нулевая высота — никакого столбца
                            let x = field_x as isize + (slot_w * i + sub_w * si) as isize + 1;
                            for dy in 0..hgt {
                                if x <= (field_x + field_w) as isize {
                                    g.text(x, base - dy, "█", line_col);
                                }
                            }
                        }
                    }
                    Dataset::Line { values } => {
                        for (i, v) in values.iter().enumerate() {
                            let x = slot_center(i) + field_x as isize;
                            let py = y + row_of(*v).clamp(0, FIELD_H as isize);
                            g.text(x, py, "●", line_col);
                        }
                    }
                }
            }
            for (i, c) in d.cats.iter().enumerate() {
                let x = field_x as isize + (slot_w * i) as isize;
                g.text(x, y + FIELD_H as isize + 2, &fit_to_width(c, slot_w), plain);
            }
        },
    )
}

/// число без хвостовых нулей
fn fmt_short(v: f64) -> String {
    let s = format!("{v:.2}");
    s.trim_end_matches('0').trim_end_matches('.').to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parsed(src: &str) -> Diagram {
        parse(src).expect("график разобран")
    }

    #[test]
    fn categories_bars_and_lines() {
        let d = parsed(
            "xychart\n  title Продажи\n  x-axis [янв, фев, мар]\n  y-axis \"Выручка\" 4000 --> 11000\n  bar [5000, 6000, 7500]\n  line \"avg\" [5000, 6000, 7500]\n",
        );
        assert_eq!(d.title.as_deref(), Some("Продажи"));
        assert_eq!(d.cats, ["янв", "фев", "мар"]);
        assert_eq!(d.y_range, (4000.0, 11000.0));
        assert_eq!(d.sets.len(), 2);
    }

    #[test]
    fn numeric_x_axis_becomes_indices() {
        let d = parsed(
            "xychart\n  x-axis \"Годы\" 2020 --> 2023\n  y-axis 0 --> 100\n  line [10, 20, 30, 40]\n",
        );
        assert_eq!(d.cats, ["0", "1", "2", "3"]);
    }

    #[test]
    fn y_range_is_required() {
        // шкала обязательна (README): терминал не угадывает диапазон,
        // без неё отрицательные значения прижимались к нулю (D13)
        assert!(parse("xychart\n  line [5, 20]\n").is_none());
        assert!(parse("xychart\n  x-axis [a, b]\n  line [-15, -10]\n").is_none());
        // с диапазоном отрицательные значения разбираются
        let d = parsed("xychart\n  x-axis [a, b]\n  y-axis -20 --> 0\n  line [-15, -10]\n");
        assert_eq!(d.y_range, (-20.0, 0.0));
    }

    /// запятые в кавычках не делят категорию; длина данных сверяется (D13)
    #[test]
    fn quoted_categories_and_lengths() {
        let d = parsed(
            "xychart\n  x-axis [\"Q1, US\", \"Q2, US\"]\n  y-axis 4000 --> 11000\n  bar [11000, 5000]\n",
        );
        assert_eq!(d.cats, ["Q1, US", "Q2, US"]);
        // две категории против трёх значений — исходник
        assert!(parse("xychart\n  x-axis [a, b]\n  y-axis 0 --> 10\n  bar [1, 2, 3]\n").is_none());
        // незакрытая кавычка — исходник
        assert!(parse("xychart\n  x-axis [\"Q1, US]\n  y-axis 0 --> 10\n  bar [1, 2]\n").is_none());
    }

    /// соседние большие значения различаются: арифметика в f64 (D13)
    #[test]
    fn big_values_stay_apart() {
        let d = parsed(
            "xychart\n  x-axis [a, b, c]\n  y-axis 100000000 --> 100000002\n  line [100000000, 100000001, 100000002]\n",
        );
        let out = draw(&d, 80, layout::Look::Lines).expect("нарисован");
        let Output::Rows(picture) = out else {
            panic!("знаковый путь");
        };
        let rows: Vec<String> = picture
            .iter()
            .map(|r| r.iter().map(|(_, t)| t.as_str()).collect())
            .collect();
        // три точки на трёх разных рядах поля
        let mut seen_rows = Vec::new();
        for (y, r) in rows.iter().enumerate() {
            if r.contains('●') {
                seen_rows.push(y);
            }
        }
        assert_eq!(seen_rows.len(), 3, "точки на разных рядах: {rows:?}");
        seen_rows.dedup();
        assert_eq!(seen_rows.len(), 3, "ряды точек различны: {rows:?}");
        // подписи шкалы целиком левее поля, без обреза (без заголовка
        // верхняя подпись — в строке верхней границы)
        assert!(rows[0].contains("100000002"), "{rows:?}");
        assert!(rows.iter().any(|r| r.contains("100000000")), "{rows:?}");
    }

    #[test]
    fn broken_source() {
        // y-axis без диапазона
        assert!(parse("xychart\n  y-axis \"Выручка\"\n  bar [1]\n").is_none());
        // диапазон наоборот
        assert!(parse("xychart\n  y-axis 100 --> 0\n  bar [1]\n").is_none());
        // значения не числа
        assert!(parse("xychart\n  line [много]\n").is_none());
        // наборов нет
        assert!(parse("xychart\n  x-axis [a, b]\n  y-axis 0 --> 10\n")
            .unwrap()
            .sets
            .is_empty());
        // не то
        assert!(parse("pie\n  \"A\" : 1\n").is_none());
    }

    #[test]
    fn drawn_with_bars_and_line() {
        let d = parsed(
            "xychart\n  title Продажи\n  x-axis [янв, фев]\n  y-axis 0 --> 100\n  bar [80, 40]\n  line [60, 20]\n",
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
        for label in ["Продажи", "янв", "фев", "█", "●", "100", "0"] {
            assert!(text.contains(label), "{label}: {text}");
        }
    }

    #[test]
    fn too_wide_is_source() {
        let cats: String = (0..40)
            .map(|i| format!("кат{i}"))
            .collect::<Vec<_>>()
            .join(", ");
        let vals: String = (0..40).map(|_| "5").collect::<Vec<_>>().join(", ");
        let d = parsed(&format!(
            "xychart\n  x-axis [{cats}]\n  y-axis 0 --> 10\n  bar [{vals}]\n"
        ));
        assert!(draw(&d, 30, layout::Look::Lines).is_none());
    }
}
