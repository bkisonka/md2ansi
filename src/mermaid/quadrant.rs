//! Квадрантная диаграмма (`quadrantChart`): точки в координатах 0..1 на
//! поле из четырёх квадрантов с подписями.
//!
//! Ось X — слева направо, Y — снизу вверх (у mermaid Y растёт вверх);
//! экранный ряд считается от нижней строки поля. Подписи квадрантов —
//! в углах четвертей. `classDef`, стили точек (`radius`, `color`…) и
//! `:::класс` пропускаются — точки рисуются кружками.

use super::canvas::{Pen, Stroke};
use super::label::clean_label;
use super::layout::{self, Output};
use crate::ansi::Style;
use crate::width::{fit_to_width, str_width};

/// пределы: что больше — исходник
const MAX_POINTS: usize = 100;
const MAX_CELLS: usize = 120_000;
/// размер поля в клетках: ширина и высота (внутри рамки)
const FIELD_W: usize = 32;
const FIELD_H: usize = 14;
const MARGIN: usize = 1;

struct Point {
    name: String,
    x: f32,
    y: f32,
}

pub(crate) struct Diagram {
    title: Option<String>,
    x_axis: (Option<String>, Option<String>),
    y_axis: (Option<String>, Option<String>),
    quadrants: [Option<String>; 4],
    points: Vec<Point>,
}

pub(crate) fn parse(src: &str) -> Option<Diagram> {
    let mut title = None;
    let mut x_axis = (None, None);
    let mut y_axis = (None, None);
    let mut quadrants: [Option<String>; 4] = [None, None, None, None];
    let mut points = Vec::new();
    let mut headed = false;
    for line in src.lines() {
        let raw = line.trim();
        if raw.is_empty() || raw.starts_with("%%") {
            continue;
        }
        if !headed {
            if !raw.eq_ignore_ascii_case("quadrantchart") {
                return None;
            }
            headed = true;
            continue;
        }
        // оформление — по ПЕРВОМУ токену: точка с «class» в имени
        // («First class route») директивой не является (D18)
        if raw
            .split_whitespace()
            .next()
            .is_some_and(|t| t == "classDef" || t == "class")
        {
            continue;
        }
        // строка точки: `Имя: [0.3, 0.6]` (стили после координат отброшены;
        // `:::класс` перед двоеточием тоже)
        if let Some((name, rest)) = raw.split_once(':') {
            let name = name.trim().trim_end_matches(':').trim();
            let mut body = rest.trim();
            // `Имя ::: класс : [x, y]` — класс пропускается
            if body.starts_with("::") {
                let i = body.find('[')?;
                body = &body[i..];
            }
            let coords = body.strip_prefix('[')?.strip_suffix(']')?;
            let (x, y) = coords.split_once(',')?;
            let Ok(x) = x.trim().parse::<f32>() else {
                return None;
            };
            let Ok(y) = y.trim().parse::<f32>() else {
                return None;
            };
            if !(0.0..=1.0).contains(&x) || !(0.0..=1.0).contains(&y) {
                return None;
            }
            // `:::класс` в имени — отрезается
            let name = match name.find(":::") {
                Some(i) => &name[..i],
                None => name,
            };
            let name = clean_label(name);
            if name.is_empty() {
                return None;
            }
            if points.len() >= MAX_POINTS {
                return None;
            }
            points.push(Point { name, x, y });
            continue;
        }
        if let Some(rest) = kw_arg(raw, "title") {
            title = Some(clean_label(rest.trim()));
            continue;
        }
        if let Some(rest) = kw_arg(raw, "x-axis") {
            x_axis = axis_pair(rest);
            continue;
        }
        if let Some(rest) = kw_arg(raw, "y-axis") {
            y_axis = axis_pair(rest);
            continue;
        }
        let mut matched = false;
        for q in 1..=4 {
            if let Some(rest) = kw_arg(raw, &format!("quadrant-{q}")) {
                let name = clean_label(rest.trim());
                quadrants[q - 1] = (!name.is_empty()).then_some(name);
                matched = true;
            }
        }
        if matched {
            continue;
        }
        return None;
    }
    if !headed {
        return None;
    }
    Some(Diagram {
        title,
        x_axis,
        y_axis,
        quadrants,
        points,
    })
}

fn kw_arg<'a>(raw: &'a str, kw: &str) -> Option<&'a str> {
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

/// `низ --> верх` → пара подписей; одна подпись — только низ
fn axis_pair(rest: &str) -> (Option<String>, Option<String>) {
    let rest = rest.trim();
    match rest.split_once("-->") {
        Some((low, high)) => (
            Some(clean_label(low.trim())),
            Some(clean_label(high.trim())),
        ),
        None => (Some(clean_label(rest)), None),
    }
}

// ---------------------------------------------------------------- рисунок

pub(crate) fn draw(d: &Diagram, width: usize, look: layout::Look<'_>) -> Option<Output> {
    // канва: поле с рамкой, точки на своих местах, подписи списком вокруг
    let h = FIELD_H
        + 4
        + usize::from(d.title.is_some())
        + usize::from(d.y_axis.1.is_some())
        + usize::from(d.y_axis.0.is_some())
        + usize::from(d.x_axis.0.is_some() || d.x_axis.1.is_some());
    let w = MARGIN
        + FIELD_W
        + 2
        + d.points
            .iter()
            .map(|p| str_width(&p.name) + 3)
            .max()
            .unwrap_or(0)
        + 2;
    let w = w.max(MARGIN + FIELD_W + 4);
    if w > width {
        return None;
    }
    let brief = super::surface::brief(look, MAX_CELLS);
    let plain = Style::default();
    let line = Pen::Line;
    brief.draw(
        w,
        h,
        |cv| {
            let mut y = 0isize;
            if d.title.is_some() {
                cv.text(
                    MARGIN as isize,
                    y,
                    d.title.as_deref().unwrap_or(""),
                    Pen::Title,
                );
                y += 1;
            }
            if let Some(top) = &d.y_axis.1 {
                cv.text((MARGIN + FIELD_W + 2) as isize, y, top, Pen::Text);
                y += 1;
            }
            // рамка поля
            for i in 0..=FIELD_W {
                cv.put((MARGIN + i) as isize, y, '─', line);
                cv.put((MARGIN + i) as isize, y + FIELD_H as isize + 1, '─', line);
            }
            for j in 0..=FIELD_H + 1 {
                let j = j as isize;
                cv.put(MARGIN as isize, y + j, '│', line);
                cv.put((MARGIN + FIELD_W) as isize, y + j, '│', line);
            }
            cv.put(MARGIN as isize, y, '┌', line);
            cv.put((MARGIN + FIELD_W) as isize, y, '┐', line);
            cv.put(MARGIN as isize, y + FIELD_H as isize + 1, '└', line);
            cv.put(
                (MARGIN + FIELD_W) as isize,
                y + FIELD_H as isize + 1,
                '┘',
                line,
            );
            // средние линии квадрантов
            cv.vline(
                (MARGIN + FIELD_W / 2) as isize,
                y,
                y + FIELD_H as isize + 1,
                Stroke::Dotted,
            );
            cv.hline(
                MARGIN as isize,
                (MARGIN + FIELD_W) as isize,
                y + FIELD_H as isize / 2 + 1,
                Stroke::Dotted,
            );
            // подписи квадрантов в углах четвертей; mid_y — ряд пунктирного
            // разделителя, нижние подписи — под ним: раньше SW/SE оказывались
            // выше разделителя (D18)
            let half_w = FIELD_W / 2;
            let mid_y = y + FIELD_H as isize / 2 + 1;
            for (slot, name) in d.quadrants.iter().enumerate() {
                let Some(name) = name else { continue };
                let (qx, qy) = match slot {
                    0 => ((MARGIN + half_w + 1) as isize, y + 1),
                    1 => ((MARGIN + 1) as isize, y + 1),
                    2 => ((MARGIN + 1) as isize, mid_y + 1),
                    _ => ((MARGIN + half_w + 1) as isize, mid_y + 1),
                };
                cv.text(
                    qx,
                    qy,
                    &fit_to_width(name, half_w.saturating_sub(2)),
                    Pen::Text,
                );
            }
            // точки: экранная строка = верх поля + (1 - y) * высота.
            // Совпавшие координаты — одна точка с общей меткой: раньше
            // вторая точка замещала первую (D18)
            let mut placed: Vec<(isize, isize, String)> = Vec::new();
            for p in &d.points {
                let px = (MARGIN + 1) as isize + (p.x * (FIELD_W - 2) as f32) as isize;
                let py = y + 1 + ((1.0 - p.y) * (FIELD_H - 1) as f32) as isize;
                if let Some(cell) = placed.iter_mut().find(|(x, yy, _)| *x == px && *yy == py) {
                    cell.2.push_str("; ");
                    cell.2.push_str(&p.name);
                    continue;
                }
                placed.push((px, py, p.name.clone()));
            }
            for (px, py, name) in &placed {
                cv.put(*px, *py, '●', line);
                // подпись — до края канвы: ширина канвы уже резервирует место
                // под самое длинное имя, рамку поля она не пересекает
                let room = w.saturating_sub(*px as usize + 2);
                cv.text(px + 2, *py, &fit_to_width(name, room), Pen::Text);
            }
            y += FIELD_H as isize + 1;
            if let Some(bottom) = &d.y_axis.0 {
                cv.text((MARGIN + 1) as isize, y, bottom, Pen::Text);
            }
            if d.x_axis.0.is_some() || d.x_axis.1.is_some() {
                let mut tail = String::new();
                if let Some(left) = &d.x_axis.0 {
                    tail.push_str(left);
                }
                if let Some(right) = &d.x_axis.1 {
                    if !tail.is_empty() {
                        tail.push_str(" ── ");
                    }
                    tail.push_str(right);
                }
                // ось X — по центру поля
                cv.text(
                    (MARGIN + 1) as isize,
                    y + 1,
                    &fit_to_width(&tail, FIELD_W),
                    Pen::Text,
                );
            }
        },
        |_r| {},
        |g, _ink| {
            // знаки: рамка и точки текстом
            let mut y = 0isize;
            if d.title.is_some() {
                g.text(MARGIN as isize, y, d.title.as_deref().unwrap_or(""), plain);
                y += 1;
            }
            if let Some(top) = &d.y_axis.1 {
                g.text((MARGIN + FIELD_W + 2) as isize, y, top, plain);
                y += 1;
            }
            for i in 0..=FIELD_W {
                g.text((MARGIN + i) as isize, y, "─", plain);
                g.text((MARGIN + i) as isize, y + FIELD_H as isize + 1, "─", plain);
            }
            for j in 0..=FIELD_H + 1 {
                let j = j as isize;
                g.text(MARGIN as isize, y + j, "│", plain);
                g.text((MARGIN + FIELD_W) as isize, y + j, "│", plain);
            }
            let half_w = FIELD_W / 2;
            let half_h = FIELD_H / 2;
            g.text((MARGIN + half_w) as isize, y, "┬", plain);
            g.text(
                (MARGIN + half_w) as isize,
                y + FIELD_H as isize + 1,
                "┴",
                plain,
            );
            g.text(MARGIN as isize, y + FIELD_H as isize / 2 + 1, "├", plain);
            g.text(
                (MARGIN + FIELD_W) as isize,
                y + FIELD_H as isize / 2 + 1,
                "┤",
                plain,
            );
            for (slot, name) in d.quadrants.iter().enumerate() {
                let Some(name) = name else { continue };
                let (qx, qy) = match slot {
                    0 => ((MARGIN + half_w + 1) as isize, y + 1),
                    1 => ((MARGIN + 1) as isize, y + 1),
                    2 => (
                        (MARGIN + 1) as isize,
                        y + FIELD_H as isize - half_h as isize,
                    ),
                    _ => (
                        (MARGIN + half_w + 1) as isize,
                        y + FIELD_H as isize - half_h as isize,
                    ),
                };
                g.text(qx, qy, &fit_to_width(name, half_w.saturating_sub(2)), plain);
            }
            for p in &d.points {
                let px = (MARGIN + 1) as isize + (p.x * (FIELD_W - 2) as f32) as isize;
                let py = y + 1 + ((1.0 - p.y) * (FIELD_H - 1) as f32) as isize;
                g.text(px, py, "●", plain);
                g.text(px + 2, py, &p.name, plain);
            }
            y += FIELD_H as isize + 1;
            if let Some(bottom) = &d.y_axis.0 {
                g.text((MARGIN + 1) as isize, y, bottom, plain);
            }
            if d.x_axis.0.is_some() || d.x_axis.1.is_some() {
                let mut tail = String::new();
                if let Some(left) = &d.x_axis.0 {
                    tail.push_str(left);
                }
                if let Some(right) = &d.x_axis.1 {
                    if !tail.is_empty() {
                        tail.push_str(" ── ");
                    }
                    tail.push_str(right);
                }
                g.text(
                    (MARGIN + 1) as isize,
                    y + 1,
                    &fit_to_width(&tail, FIELD_W),
                    plain,
                );
            }
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parsed(src: &str) -> Diagram {
        parse(src).expect("квадрант разобран")
    }

    #[test]
    fn axes_quadrants_points() {
        let d = parsed(
            "quadrantChart\n  title Кампании\n  x-axis Низкий охват --> Высокий охват\n  y-axis Низкий --> Высокий\n  quadrant-1 Развить\n  quadrant-2 Продвинуть\n  Кампания A: [0.3, 0.6]\n  Кампания B: [0.8, 0.1]\n",
        );
        assert_eq!(d.title.as_deref(), Some("Кампании"));
        assert_eq!(d.x_axis.0.as_deref(), Some("Низкий охват"));
        assert_eq!(d.x_axis.1.as_deref(), Some("Высокий охват"));
        assert_eq!(d.y_axis.1.as_deref(), Some("Высокий"));
        assert_eq!(d.quadrants[0].as_deref(), Some("Развить"));
        assert_eq!(d.quadrants[1].as_deref(), Some("Продвинуть"));
        assert_eq!(d.points.len(), 2);
        assert_eq!((d.points[0].x, d.points[0].y), (0.3, 0.6));
    }

    #[test]
    fn broken_source() {
        // координата вне диапазона
        assert!(parse("quadrantChart\n  A: [1.5, 0.2]\n").is_none());
        // отрицательная
        assert!(parse("quadrantChart\n  A: [-0.1, 0.2]\n").is_none());
        // без координат
        assert!(parse("quadrantChart\n  A: точка\n").is_none());
        // не то
        assert!(parse("pie x\n").is_none());
        assert!(parse("quadrantChart\n").unwrap().points.is_empty());
    }

    #[test]
    fn classes_are_skipped() {
        let d = parsed(
            "quadrantChart\n  Кампания B:::класс1: [0.45, 0.23]\n  classDef класс1 color: #109060\n",
        );
        assert_eq!(d.points.len(), 1);
        assert_eq!(d.points[0].name, "Кампания B");
    }

    /// нижние подписи квадрантов — ниже пунктирного разделителя (D18)
    #[test]
    fn bottom_labels_below_mid() {
        let d = parsed(
            "quadrantChart\n  quadrant-1 NE\n  quadrant-2 NW\n  quadrant-3 SW\n  quadrant-4 SE\n  A: [0.8, 0.3]\n",
        );
        let out = draw(&d, 80, layout::Look::Lines).expect("нарисован");
        let Output::Rows(picture) = out else {
            panic!("знаковый путь");
        };
        let rows: Vec<String> = picture
            .iter()
            .map(|r| r.iter().map(|(_, t)| t.as_str()).collect())
            .collect();
        let at = |name: &str| rows.iter().position(|r| r.contains(name)).expect(name);
        let (nw, sw) = (at("NW"), at("SW"));
        let mid = at("╌╌");
        assert!(nw < mid, "NW над разделителем: {nw} < {mid}");
        assert!(sw > mid, "SW ниже разделителя: {sw} > {mid}");
        assert_eq!(at("SE"), sw, "SE на одном ряду со SW");
    }

    /// точка с «class» в имени — точка, а не директива оформления (D18)
    #[test]
    fn class_in_name_is_a_point() {
        let d = parsed("quadrantChart\n  First class route: [0.8, 0.3]\n");
        assert_eq!(d.points.len(), 1);
        assert_eq!(d.points[0].name, "First class route");
        let out = draw(&d, 80, layout::Look::Lines).expect("нарисован");
        let Output::Rows(picture) = out else {
            panic!("знаковый путь");
        };
        let rows: Vec<String> = picture
            .iter()
            .map(|r| r.iter().map(|(_, t)| t.as_str()).collect())
            .collect();
        // точка у правого края: подпись обрезана по месту, но точка на месте
        let mut dots = 0;
        let mut has_name = false;
        for r in &rows {
            dots += r.matches('●').count();
            if r.contains("Firs") {
                has_name = true;
            }
        }
        assert_eq!(dots, 1, "точка нарисована");
        assert!(has_name, "начало подписи видно: {rows:?}");
    }

    /// совпавшие координаты — одна точка с общей меткой, обе сохранены (D18)
    #[test]
    fn colliding_points_share_label() {
        let d = parsed("quadrantChart\n  A: [0.2, 0.2]\n  B: [0.21, 0.21]\n");
        let out = draw(&d, 80, layout::Look::Lines).expect("нарисован");
        let Output::Rows(picture) = out else {
            panic!("знаковый путь");
        };
        let text: String = picture
            .iter()
            .map(|r| r.iter().map(|(_, t)| t.as_str()).collect::<String>())
            .collect();
        assert!(text.contains("A; B"), "общая метка: {text}");
        assert_eq!(text.matches('●').count(), 1, "точка одна");
    }

    #[test]
    fn points_on_field_sides() {
        let d = parsed(
            "quadrantChart\n  x-axis Лево --> Право\n  y-axis Низ --> Верх\n  ЛевоВерх: [0.1, 0.9]\n  ПравоНиз: [0.9, 0.1]\n",
        );
        let out = draw(&d, 80, layout::Look::Lines).expect("нарисован");
        let Output::Rows(picture) = out else {
            panic!("знаковый путь");
        };
        let rows: Vec<String> = picture
            .iter()
            .map(|r| r.iter().map(|(_, t)| t.as_str()).collect())
            .collect();
        // точки в своих квадрантах: ЛевоВерх — верхняя половина, ПравоНиз — нижняя
        let top = rows.iter().take(FIELD_H / 2).cloned().collect::<String>();
        let bottom = rows.iter().skip(FIELD_H / 2).cloned().collect::<String>();
        assert!(top.contains("ЛевоВерх"), "{top}");
        assert!(bottom.contains("ПравоНиз"), "{bottom}");
        assert!(text_axis(rows).contains("Лево"), "ось X");
    }

    fn text_axis(rows: Vec<String>) -> String {
        rows.join("\n")
    }
}
