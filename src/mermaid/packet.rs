//! Пакет (`packet`, старое имя `packet-beta`): разряды регистров рядами —
//! каждое поле занимает биты [start..=end], ряд — 32 разряда.
//!
//! Сокращённая форма `+N` продолжает поле за полем. Поля с шириной в клетку
//! (1–2 разряда) не подписываются — места нет. Дирижировка `bitOrder`,
//! `showBits` и прочая конфигурация пропускается; перекрытие полей или
//! незакрытая кавычка — исходник.

use super::canvas::Pen;
use super::label::clean_label;
use super::layout::{self, Output};
use crate::ansi::Style;
use crate::width::fit_to_width;

/// разрядов в ряде
const BITS_PER_ROW: usize = 32;
/// пределы: что больше — исходник
const MAX_FIELDS: usize = 100;
const MAX_CELLS: usize = 120_000;
const MARGIN: usize = 1;

struct Field {
    label: String,
    /// первый и последний разряд
    from: usize,
    to: usize,
}

pub(crate) struct Diagram {
    rows: Vec<Vec<Field>>,
}

pub(crate) fn parse(src: &str) -> Option<Diagram> {
    let mut fields: Vec<Field> = Vec::new();
    let mut headed = false;
    let mut cursor = 0usize;
    for line in src.lines() {
        let raw = line.trim();
        if raw.is_empty() || raw.starts_with("%%") {
            continue;
        }
        if !headed {
            if !(raw.eq_ignore_ascii_case("packet") || raw.eq_ignore_ascii_case("packet-beta")) {
                return None;
            }
            headed = true;
            continue;
        }
        // `start-end: "метка"` или `+N: "метка"`
        let (range, label) = raw.split_once(':')?;
        let label = label.trim();
        let label = label.strip_prefix('"')?;
        let label = label.strip_suffix('"')?;
        let range = range.trim();
        let (from, to) = if let Some(count) = range.strip_prefix('+') {
            let n: usize = count.trim().parse().ok()?;
            if n == 0 {
                return None;
            }
            (cursor, cursor + n - 1)
        } else {
            let (a, b) = range.split_once('-')?;
            let from: usize = a.trim().parse().ok()?;
            let to: usize = b.trim().parse().ok()?;
            if to < from {
                return None;
            }
            (from, to)
        };
        if to >= BITS_PER_ROW * MAX_FIELDS / BITS_PER_ROW * BITS_PER_ROW * 8 {
            return None;
        }
        // перекрытие с уже написанным — исходник
        if from < cursor {
            return None;
        }
        cursor = to + 1;
        if fields.len() >= MAX_FIELDS {
            return None;
        }
        fields.push(Field {
            label: clean_label(label),
            from,
            to,
        });
    }
    // пустой пакет разбирается — его отбросит раскладка
    if !headed {
        return None;
    }
    // поля по рядам: 0..31, 32..63, …
    let mut rows: Vec<Vec<Field>> = Vec::new();
    for f in fields {
        let (rf, rt) = (f.from / BITS_PER_ROW, f.to / BITS_PER_ROW);
        if rows.len() <= rt {
            rows.resize_with(rt + 1, Vec::new);
        }
        if rf != rt {
            // поле через границу рядов mermaid режет по границе — не рисуем
            return None;
        }
        rows[rt].push(f);
    }
    Some(Diagram { rows })
}

/// подпись поля: по клетке на разряд, метка влезает от трёх разрядов
fn field_label(f: &Field) -> String {
    let w = f.to - f.from + 1;
    if w < 3 {
        return String::new();
    }
    fit_to_width(&f.label, w - 1)
}

pub(crate) fn draw(d: &Diagram, width: usize, look: layout::Look<'_>) -> Option<Output> {
    // ряд: 32 клетки по разряду на бит, рамка сверху и снизу, разделители
    // на границах полей, подписи по центру полей
    let mut lines: Vec<String> = Vec::new();
    for fields in &d.rows {
        let mut top = vec!['┌'];
        let mut mid = vec!['│'];
        let mut bot = vec!['└'];
        let mut labels: Vec<(usize, usize, String)> = Vec::new();
        let mut boundaries: Vec<usize> = Vec::new();
        let mut used = 0usize;
        for f in fields {
            let lo = f.from % BITS_PER_ROW;
            // пустые разряды перед полем
            while used < lo {
                top.push('─');
                mid.push(' ');
                bot.push('─');
                used += 1;
            }
            let w = f.to - f.from + 1;
            boundaries.push(lo);
            boundaries.push(lo + w);
            labels.push((lo, w, field_label(f)));
            for _ in 0..w {
                top.push('─');
                mid.push(' ');
                bot.push('─');
                used += 1;
            }
        }
        // дозаполнение ровно до BITS_PER_ROW: `<=` добавлял лишнюю клетку,
        // и вторая половина пакета выходила на клетку шире первой
        while used < BITS_PER_ROW {
            top.push('─');
            mid.push(' ');
            bot.push('─');
            used += 1;
        }
        top.push('┐');
        mid.push('│');
        bot.push('┘');
        // подписи по центру полей
        for (lo, w, label) in &labels {
            let pad = (w - label.chars().count()) / 2;
            for (k, ch) in label.chars().enumerate() {
                let cell = 1 + lo + pad + k;
                if (1..=BITS_PER_ROW).contains(&cell) {
                    mid[cell] = ch;
                }
            }
        }
        // внутренние границы полей: ┬ сверху и ┴ снизу
        for &b in &boundaries {
            if b > 0 && b < BITS_PER_ROW {
                if top[b] == '─' {
                    top[b] = '┬';
                }
                if bot[b] == '─' {
                    bot[b] = '┴';
                }
            }
        }
        let t: String = top.into_iter().collect();
        #[cfg(test)]
        eprintln!("[packet top] {} len={}", t, t.chars().count());
        lines.push(t);
        lines.push(mid.into_iter().collect());
        lines.push(bot.into_iter().collect());
        lines.push(String::new());
    }
    let w = lines.iter().map(|l| l.chars().count()).max().unwrap_or(0) + MARGIN + 1;
    let h = lines.len();
    if w > width {
        return None;
    }
    let brief = super::surface::brief(look, MAX_CELLS);
    let plain = Style::default();
    let pen = Pen::Line;
    brief.draw(
        w,
        h,
        |cv| {
            for (k, text) in lines.iter().enumerate() {
                if !text.is_empty() {
                    cv.text(MARGIN as isize, k as isize, text, pen);
                }
            }
        },
        |_r| {},
        |g, _ink| {
            for (k, text) in lines.iter().enumerate() {
                if !text.is_empty() {
                    g.text(MARGIN as isize, k as isize, text, plain);
                }
            }
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parsed(src: &str) -> Diagram {
        parse(src).expect("пакет разобран")
    }

    #[test]
    fn ranges_and_shorthand() {
        let d =
            parsed("packet\n  0-15: \"Source Port\"\n  16-31: \"Destination\"\n  +8: \"Type\"\n");
        // 32-39 — второй ряд
        assert_eq!(d.rows.len(), 2);
        assert_eq!(d.rows[0].len(), 2);
        assert_eq!((d.rows[0][0].from, d.rows[0][0].to), (0, 15));
        assert_eq!((d.rows[1][0].from, d.rows[1][0].to), (32, 39));
    }

    #[test]
    fn rows_split_at_32_bits() {
        let d = parsed("packet-beta\n  0-31: \"Header\"\n  32-63: \"Data\"\n");
        assert_eq!(d.rows.len(), 2);
    }

    #[test]
    fn broken_source() {
        // перекрытие
        assert!(parse("packet\n  0-15: \"A\"\n  10-20: \"B\"\n").is_none());
        // конец меньше начала
        assert!(parse("packet\n  15-0: \"A\"\n").is_none());
        // метка без кавычек
        assert!(parse("packet\n  0-15: A\n").is_none());
        // незакрытая кавычка
        assert!(parse("packet\n  0-15: \"A\n").is_none());
        // нулевое поле в сокращённой форме
        assert!(parse("packet\n  +0: \"A\"\n").is_none());
        // не то; пустой пакет разбирается — его отбросит раскладка
        assert!(parse("journey\n  x: 3: y\n").is_none());
        assert!(parse("packet\n").unwrap().rows.is_empty());
    }

    #[test]
    fn drawn_as_boxes() {
        let d = parsed("packet\n  0-15: \"Source\"\n  16-31: \"Dest\"\n");
        let out = draw(&d, 60, layout::Look::Lines).expect("нарисован");
        let Output::Rows(picture) = out else {
            panic!("знаковый путь");
        };
        let text: String = picture
            .iter()
            .map(|r| r.iter().map(|(_, t)| t.as_str()).collect::<String>())
            .collect::<Vec<_>>()
            .join("\n");
        println!(
            "[packet рисован] {:?}",
            picture
                .iter()
                .map(|r| r.iter().map(|(_, t)| t.as_str()).collect::<String>())
                .collect::<Vec<_>>()
        );
        for label in ["Source", "Dest", "┌", "┘", "┬", "┴"] {
            assert!(text.contains(label), "{label}: {text}");
        }
    }
}
