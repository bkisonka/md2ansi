//! Диаграмма Ганта (`gantt`): задачи — полосы на шкале времени, секции —
//! жирными заголовками.
//!
//! Без крейтов: даты `YYYY-MM-DD` переводятся в дневные номера по
//! григорианскому календарю (формула Хиннанта), длительности — `Nd`/`Nw`
//! (можно дробные). Другие форматы дат (часы, таймстампы) — исходник.
//!
//! Порядок метаданных — как у mermaid: теги (`done`, `active`, `crit`,
//! `milestone`) первыми, дальше [id,] старт, конец. Старт по умолчанию —
//! конец предыдущей задачи; `after id1 id2` — максимальный конец
//! перечисленных. `excludes`, `vert`, клики — пропускаются (полосы
//! непрерывные). Метки: `█` активная, `▒` сделанная, `▓` критическая,
//! `◆` milestone. Ось подписана крайними датами шкалы.

use std::collections::HashMap;

use super::canvas::Pen;
use super::label::clean_label;
use super::layout::{self, Output};
use crate::ansi::Style;
use crate::width::{fit_to_width, str_width};

/// пределы: что больше — исходник
const MAX_TASKS: usize = 200;
const MAX_CELLS: usize = 120_000;
/// уже шкала — исходник
const MIN_CHART: usize = 8;
/// естественная ширина шкалы: шире панель не растягивает рисунок
const DEFAULT_CHART: usize = 32;
const LABEL_MAX: usize = 24;
const MARGIN: usize = 1;
/// внутренняя шкала — секунды: дробные длительности (0.5d) не
/// округляются до целых дней, дата форматируется только на выводе
const SECS_PER_DAY: i64 = 86_400;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tag {
    Plain,
    Done,
    Active,
    Crit,
    Milestone,
}

#[derive(Clone)]
struct Task {
    name: String,
    start: i64,
    end: i64,
    tag: Tag,
}

#[derive(Clone)]
pub(crate) struct Diagram {
    title: Option<String>,
    /// (имя секции или None, задачи)
    sections: Vec<(Option<String>, Vec<Task>)>,
    /// шкала и её крайние даты
    t0: i64,
    t1: i64,
    date0: String,
    date1: String,
}

// ---------------------------------------------------------------- календарь

/// YYYY-MM-DD → номер секунд от 1970-01-01 00:00 (Хиннант); None — не дата
fn date_to_secs(s: &str) -> Option<i64> {
    let b = s.as_bytes();
    if b.len() != 10 || b[4] != b'-' || b[7] != b'-' {
        return None;
    }
    if !(b[0..4].iter().all(u8::is_ascii_digit)
        && b[5..7].iter().all(u8::is_ascii_digit)
        && b[8..10].iter().all(u8::is_ascii_digit))
    {
        return None;
    }
    let y: i64 = s[0..4].parse().ok()?;
    let m: i64 = s[5..7].parse().ok()?;
    let d: i64 = s[8..10].parse().ok()?;
    if !(1..=12).contains(&m) || d < 1 || d > month_len(y, m) {
        return None;
    }
    Some(days_from_civil(y, m, d) * SECS_PER_DAY)
}

fn is_leap(y: i64) -> bool {
    (y % 4 == 0 && y % 100 != 0) || y % 400 == 0
}

fn month_len(y: i64, m: i64) -> i64 {
    match m {
        2 if is_leap(y) => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

/// Хиннант, days_from_civil: число дней от 1970-01-01
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

/// обратная формула: дневной номер → YYYY-MM-DD
/// обратная формула Хиннанта: дневной номер → (год, месяц, день)
fn civil_from_days(z: i64) -> (i64, i64, i64) {
    let z = z + 719468;
    let era = if z >= 0 { z } else { z - 146096 } / 146097;
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (y + i64::from(m <= 2), m, d)
}

/// момент в секундах → YYYY-MM-DD: дата того дня, где момент оказался
fn secs_to_date(t: i64) -> String {
    let (y, m, d) = civil_from_days(t.div_euclid(SECS_PER_DAY));
    format!("{y:04}-{m:02}-{d:02}")
}

/// длительность `Nd`/`Nw`, можно дробную → секунд; другое — None.
/// Суффикс снимается проверкой, а не байтовым срезом: `split_at(len-1)`
/// попадал в середину многобайтового знака и ронял процесс на кириллическом
/// идентификаторе задачи. Дробь не округляется до целых дней: `0.5d`
/// оставался бы полднём, а не сутками (D07)
fn duration_to_secs(s: &str) -> Option<i64> {
    let (number, factor) = if let Some(n) = s.strip_suffix('d') {
        (n, 1.0)
    } else {
        (s.strip_suffix('w')?, 7.0)
    };
    let n: f64 = number.parse().ok()?;
    Some((n * factor * SECS_PER_DAY as f64).max(0.0).round() as i64)
}

// ---------------------------------------------------------------- разбор

pub(crate) fn parse(src: &str) -> Option<Diagram> {
    let mut b = Builder {
        title: None,
        sections: vec![(None, Vec::new())],
        ends: HashMap::new(),
        starts: HashMap::new(),
        prev_end: None,
        date_format_ok: true,
        headed: false,
    };
    for line in src.lines() {
        let raw = line.trim();
        if raw.is_empty() || raw.starts_with("%%") {
            continue;
        }
        if !b.headed {
            if !raw.eq_ignore_ascii_case("gantt") {
                return None;
            }
            b.headed = true;
            continue;
        }
        if let Some(rest) = kw_value(raw, "title") {
            b.title = Some(clean_label(rest.trim()));
            continue;
        }
        if let Some(rest) = kw_value(raw, "dateFormat") {
            // только дневной формат: прочие (часы, таймстампы) — исходник
            b.date_format_ok &= rest.trim() == "YYYY-MM-DD";
            continue;
        }
        // axisFormat, excludes, tickInterval, todayMarker, click — на полосы
        // не влияют: пропустить
        if kw_value(raw, "axisFormat").is_some()
            || kw_value(raw, "excludes").is_some()
            || kw_value(raw, "tickInterval").is_some()
            || kw_value(raw, "todayMarker").is_some()
            || raw.to_lowercase().starts_with("click ")
        {
            continue;
        }
        if let Some(rest) = kw_value(raw, "section") {
            let name = clean_label(rest.trim());
            b.sections
                .push(((!name.is_empty()).then_some(name), Vec::new()));
            continue;
        }
        if !b.date_format_ok {
            return None;
        }
        // задача: `Имя : метаданные`
        let (name, meta) = raw.split_once(':')?;
        let name = clean_label(name.trim());
        if name.is_empty() {
            return None;
        }
        let task = b.task(&name, meta)?;
        let last = b.sections.last_mut()?;
        last.1.push(task);
        if last.1.len() >= MAX_TASKS {
            return None;
        }
    }
    if !b.headed {
        return None;
    }
    b.finish()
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

struct Builder {
    title: Option<String>,
    sections: Vec<(Option<String>, Vec<Task>)>,
    /// концы задач по id — для `after`
    ends: HashMap<String, i64>,
    /// начала задач по id — для `until` (полоса идёт ДО старта целевой)
    starts: HashMap<String, i64>,
    prev_end: Option<i64>,
    date_format_ok: bool,
    headed: bool,
}

impl Builder {
    fn task(&mut self, name: &str, meta: &str) -> Option<Task> {
        let mut items: Vec<String> = meta.split(',').map(str::trim).map(String::from).collect();
        while items.last().is_some_and(String::is_empty) {
            items.pop();
        }
        if items.is_empty() {
            return None;
        }
        let mut tag = Tag::Plain;
        while let Some(first) = items.first() {
            tag = match first.as_str() {
                "done" => Tag::Done,
                "active" => Tag::Active,
                "crit" => Tag::Crit,
                "milestone" => Tag::Milestone,
                _ => break,
            };
            items.remove(0);
        }
        // `vert` — вертикальная метка без ряда: строка пропускается
        if items.first().is_some_and(|i| i == "vert") {
            return None;
        }
        // id: элемент при трёх и более, который не дата, не длительность
        // и не after/until
        let mut id = None;
        if items.len() >= 3 {
            let probe = items.remove(0);
            if date_to_secs(&probe).is_some()
                || duration_to_secs(&probe).is_some()
                || probe.starts_with("after ")
                || probe.starts_with("until ")
                || probe.contains(' ')
            {
                return None;
            }
            id = Some(probe);
        }
        // конец: дата | длительность | until ids (минимум их НАЧАЛ)
        let end_from = |start: i64, s: &str| -> Option<i64> {
            if let Some(d) = date_to_secs(s) {
                Some(d)
            } else if let Some(dur) = duration_to_secs(s) {
                Some(start + dur)
            } else if let Some(rest) = s.strip_prefix("until ") {
                let mut earliest = i64::MAX;
                for r in rest.split_whitespace() {
                    earliest = earliest.min(*self.starts.get(r)?);
                }
                Some(earliest)
            } else {
                None
            }
        };
        // старт: дата | after ids (максимум их КОНЦОВ) | конец предыдущей
        let start_from = |s: &str| -> Option<i64> {
            if let Some(d) = date_to_secs(s) {
                Some(d)
            } else if let Some(rest) = s.strip_prefix("after ") {
                let mut latest = i64::MIN;
                for r in rest.split_whitespace() {
                    latest = latest.max(*self.ends.get(r)?);
                }
                Some(latest)
            } else {
                None
            }
        };
        // один элемент — конец или длительность при старте от предыдущей
        // задачи; два — старт и конец
        let (start, end) = match items.len() {
            1 => {
                let st = self.prev_end?;
                (st, end_from(st, &items[0])?)
            }
            2 => {
                let st = start_from(&items[0])?;
                (st, end_from(st, &items[1])?)
            }
            _ => return None,
        };
        if end < start {
            return None;
        }
        if let Some(id) = &id {
            self.ends.insert(id.clone(), end);
            self.starts.insert(id.clone(), start);
        }
        self.prev_end = Some(end);
        Some(Task {
            name: name.to_string(),
            start,
            end,
            tag,
        })
    }

    fn finish(&self) -> Option<Diagram> {
        let mut sections = self.sections.clone();
        sections.retain(|(_, tasks)| !tasks.is_empty());
        // пустой гант — пустой рисунок: его отбросит раскладка
        let (mut t0, mut t1) = (0i64, 0i64);
        let mut date0 = String::new();
        let mut date1 = String::new();
        if !sections.is_empty() {
            t0 = i64::MAX;
            t1 = i64::MIN;
            for (_, tasks) in &sections {
                for t in tasks {
                    t0 = t0.min(t.start);
                    t1 = t1.max(t.end);
                }
            }
            date0 = secs_to_date(t0);
            date1 = secs_to_date(t1);
        }
        Some(Diagram {
            title: self.title.clone(),
            sections,
            t0,
            t1: t1.max(t0),
            date0,
            date1,
        })
    }
}

// ---------------------------------------------------------------- рисунок

/// строка рисунка: (текст, жирный)
struct Row {
    text: String,
    bold: bool,
}

fn layout_of(d: &Diagram, width: usize) -> Option<(Vec<Row>, usize, usize)> {
    // задач нет — рисовать нечего
    if d.sections.is_empty() {
        return None;
    }
    // колонка имён: самая длинная задача, обрезанная
    let mut label_w = 0usize;
    for (_, tasks) in &d.sections {
        for t in tasks {
            label_w = label_w.max(str_width(&fit_to_width(&t.name, LABEL_MAX)));
        }
    }
    label_w += MARGIN;
    // шкала естественной ширины; узкая панель сжимает её, шире — нет
    let available = width.saturating_sub(label_w + MARGIN * 2);
    let chart_w = available.min(DEFAULT_CHART);
    if chart_w < MIN_CHART {
        return None;
    }
    let span = (d.t1 - d.t0).max(SECS_PER_DAY) as f32;
    // клетка шкалы: только смещение в 0..=chart_w — имя перед полосой
    // дополняется до общей ширины колонки, иначе полосы задач с равными
    // датами начинались вразнобой (D06)
    let px = |t: i64| ((((t - d.t0) as f32 / span) * chart_w as f32).round() as usize).min(chart_w);
    let mut rows = Vec::new();
    if let Some(title) = &d.title {
        rows.push(Row {
            text: title.clone(),
            bold: true,
        });
    }
    for (name, tasks) in &d.sections {
        if let Some(name) = name {
            rows.push(Row {
                text: name.clone(),
                bold: true,
            });
        }
        for t in tasks {
            // строка задачи: имя и полоса на шкале
            let mut x0 = px(t.start);
            let mut x1 = px(t.end).max(x0 + 1);
            if t.tag == Tag::Milestone {
                x0 = x0.min(chart_w.saturating_sub(1));
                x1 = x0 + 1;
            }
            x1 = x1.min(chart_w);
            x0 = x0.min(x1.saturating_sub(1));
            let fill = match t.tag {
                Tag::Done => "▒",
                Tag::Crit => "▓",
                _ => "█",
            };
            let bar_len = (x1 - x0).max(1);
            let cells: String = if t.tag == Tag::Milestone {
                "◆".to_string()
            } else {
                fill.repeat(bar_len)
            };
            // шкала: пробелы, полоса на [x0, x1); имя дополняется до
            // ширины колонки — полоса всегда начинается ровно на шкале
            let chars: Vec<char> = vec![' '; chart_w];
            let mut rebuilt: String = chars.iter().take(x0).collect();
            rebuilt.push_str(&cells);
            rebuilt.extend(chars.iter().skip((x0 + bar_len).min(chart_w)));
            let mut text = fit_to_width(&t.name, LABEL_MAX);
            let pad = label_w.saturating_sub(str_width(&text));
            text.push_str(&" ".repeat(pad));
            text.push_str(&rebuilt);
            rows.push(Row { text, bold: false });
        }
    }
    // ось: даты с отступом колонки имён, стартовая слева шкалы, конечная —
    // у её правого края
    let mut axis = " ".repeat(label_w);
    axis.push_str(&d.date0);
    let tail = chart_w
        .saturating_sub(str_width(&d.date0))
        .saturating_sub(str_width(&d.date1));
    if tail > 0 {
        axis.push_str(&" ".repeat(tail));
    }
    axis.push_str(&d.date1);
    rows.push(Row {
        text: axis,
        bold: false,
    });
    Some((rows, label_w, chart_w))
}

pub(crate) fn draw(d: &Diagram, width: usize, look: layout::Look<'_>) -> Option<Output> {
    let (rows, label_w, chart_w) = layout_of(d, width)?;
    let w = (label_w + chart_w + MARGIN).min(width.max(label_w + MIN_CHART));
    let h = rows.len();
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
        parse(src).expect("гант разобран")
    }

    #[test]
    fn dates_durations_and_after() {
        let d = parsed(
            "gantt\n  dateFormat YYYY-MM-DD\n  section S\n  Задача A :a1, 2024-01-01, 10d\n  Задача B :after a1, 2w\n  Задача C :2024-02-01, 3d\n",
        );
        let tasks: Vec<&Task> = d.sections.iter().flat_map(|(_, t)| t.iter()).collect();
        assert_eq!(tasks.len(), 3);
        // A: 1 января + 10 дней
        assert_eq!(
            (tasks[0].start, tasks[0].end),
            (
                days_from_civil(2024, 1, 1) * SECS_PER_DAY,
                days_from_civil(2024, 1, 11) * SECS_PER_DAY
            )
        );
        // B: after a1 = конец A, + 2 недели
        assert_eq!(tasks[1].start, tasks[0].end);
        assert_eq!(tasks[1].end - tasks[1].start, 14 * SECS_PER_DAY);
        assert_eq!(d.date0, "2024-01-01");
        assert_eq!(d.date1, "2024-02-04");
    }

    #[test]
    fn tags_and_milestone() {
        let d = parsed(
            "gantt\n  dateFormat YYYY-MM-DD\n  Сделано :done, 2024-01-01, 5d\n  Крит :crit, 2024-01-02, 5d\n  Точка :milestone, m1, 2024-01-10, 0d\n",
        );
        let tasks: Vec<&Task> = d.sections.iter().flat_map(|(_, t)| t.iter()).collect();
        assert_eq!(tasks[0].tag, Tag::Done);
        assert_eq!(tasks[1].tag, Tag::Crit);
        assert_eq!(tasks[2].tag, Tag::Milestone);
        assert_eq!(tasks[2].start, tasks[2].end);
    }

    #[test]
    fn default_start_is_previous_end() {
        let d = parsed("gantt\n  dateFormat YYYY-MM-DD\n  Первая :2024-03-01, 5d\n  Вторая :3d\n");
        let tasks: Vec<&Task> = d.sections.iter().flat_map(|(_, t)| t.iter()).collect();
        assert_eq!(tasks[1].start, tasks[0].end);
    }

    #[test]
    fn broken_source() {
        // другой формат дат
        assert!(parse("gantt\n  dateFormat DD/MM/YYYY\n  A :01/02/2024, 5d\n").is_none());
        // несуществующая дата
        assert!(parse("gantt\n  dateFormat YYYY-MM-DD\n  A :2024-02-30, 5d\n").is_none());
        // задача без конца
        assert!(parse("gantt\n  dateFormat YYYY-MM-DD\n  A :2024-01-01\n").is_none());
        // after неизвестного id
        assert!(parse("gantt\n  dateFormat YYYY-MM-DD\n  A :after нет, 5d\n").is_none());
        // длительность не в днях/неделях
        assert!(parse("gantt\n  dateFormat YYYY-MM-DD\n  A :2024-01-01, 5h\n").is_none());
        // не то и пусто
        assert!(parse("timeline\n  2002 : x\n").is_none());
        assert!(parse("gantt\n").unwrap().sections.is_empty());
    }

    #[test]
    fn drawn_with_bars() {
        let d = parsed(
            "gantt\n  dateFormat YYYY-MM-DD\n  title План\n  section Работа\n  Задача A :a1, 2024-01-01, 10d\n  Задача B :done, after a1, 2d\n",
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
        for label in ["План", "Работа", "Задача A", "█", "▒", "2024-01-01"] {
            assert!(text.contains(label), "{label}: {text}");
        }
    }

    #[test]
    fn too_narrow_is_source() {
        let d = parsed("gantt\n  dateFormat YYYY-MM-DD\n  Задача A :2024-01-01, 10d\n");
        assert!(draw(&d, 12, layout::Look::Lines).is_none());
    }

    /// задачи с равными датами — равные начала и концы полос, как бы ни
    /// различались имена, включая широкие глифы (D06)
    #[test]
    fn equal_dates_equal_bars() {
        let d = parsed(
            "gantt\n  dateFormat YYYY-MM-DD\n  A :2024-01-01, 5d\n  LongName :2024-01-01, 5d\n  日本語のタスク :2024-01-01, 5d\n",
        );
        let (rows, label_w, _chart_w) = layout_of(&d, 80).expect("влезла");
        let bars: Vec<&str> = rows
            .iter()
            .map(|r| r.text.as_str())
            .filter(|t| t.contains('█'))
            .collect();
        assert_eq!(bars.len(), 3);
        // клетки до полосы, не байты: имена бывают широкими
        let start = |t: &str| str_width(&t[..t.find('█').expect("полоса на шкале")]);
        let end = |t: &str| str_width(&t[..t.rfind('█').expect("полоса на шкале")]);
        // все полосы начинаются ровно на шкале и совпадают по краям
        for t in &bars {
            assert_eq!(start(t), label_w, "начало: {t:?}");
        }
        assert_eq!(
            end(bars[0]),
            end(bars[1]),
            "концы: {:?} / {:?}",
            bars[0],
            bars[1]
        );
        assert_eq!(
            end(bars[0]),
            end(bars[2]),
            "концы: {:?} / {:?}",
            bars[0],
            bars[2]
        );
        // ось: стартовая дата на шкале, конечная — у её правого края
        let axis = rows.last().expect("ось").text.as_str();
        assert_eq!(&axis[label_w..label_w + d.date0.len()], d.date0);
        assert!(axis.trim_end().ends_with(&d.date1));
    }

    /// `until` — полоса до НАЧАЛА целевой задачи, `after` — от её конца (D07)
    #[test]
    fn until_hits_start_after_hits_end() {
        let d = parsed(
            "gantt\n  dateFormat YYYY-MM-DD\n  A :a, 2024-01-10, 5d\n  B :2024-01-01, until a\n  C :10d\n",
        );
        let tasks: Vec<&Task> = d.sections.iter().flat_map(|(_, t)| t.iter()).collect();
        // B кончается там, где A начинается
        assert_eq!(tasks[1].end, tasks[0].start);
        assert_eq!(tasks[1].end - tasks[1].start, 9 * SECS_PER_DAY);
        // C от конца B на 10 дней — шкала до 20 января, не до 25-го
        assert_eq!(d.date1, "2024-01-20");
    }

    /// дробные длительности не округляются до целых дней (D07)
    #[test]
    fn half_day_durations() {
        let d = parsed(
            "gantt\n  dateFormat YYYY-MM-DD\n  A :a, 2024-01-01, 0.5d\n  B :after a, 0.5d\n",
        );
        let tasks: Vec<&Task> = d.sections.iter().flat_map(|(_, t)| t.iter()).collect();
        assert_eq!(tasks[0].end - tasks[0].start, SECS_PER_DAY / 2);
        assert_eq!(tasks[1].start, tasks[0].end);
        assert_eq!(d.date1, "2024-01-02");
    }

    #[test]
    fn calendar_formulas() {
        // Хиннант: известные точки
        assert_eq!(days_from_civil(1970, 1, 1), 0);
        assert_eq!(civil_from_days(0), (1970, 1, 1));
        assert_eq!(
            days_from_civil(2024, 2, 29) - days_from_civil(2024, 2, 28),
            1
        );
        assert_eq!(
            secs_to_date(days_from_civil(1999, 12, 31) * SECS_PER_DAY),
            "1999-12-31"
        );
    }
}
