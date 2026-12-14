//! Git-граф (`gitGraph`): ветки — горизонтальные полосы, коммиты — кружки
//! по порядку следования, слияния — дуги с полосы на полосу.
//!
//! Разбор построчный, строгий: незакрытая кавычка в опции, неизвестная
//! ветка, мусор в хвосте — исходник. `cherry-pick` не поддержан — исходник.
//! Опция `type` меняет вид кружка: `REVERSE` — открытый, `HIGHLIGHT` —
//! двойной. Идентификатор коммита пишется над кружком, тег — под ним,
//! имя ветки — у начала полосы.

use std::collections::HashMap;

use super::canvas::{Canvas, Pen, Stroke};
use super::dots::{Grid, Inks};
use super::flow::Lexer;
use super::label::clean_label;
use super::layout::{self, Output};
use super::Raster;
use crate::ansi::Style;
use crate::width::str_width;

/// пределы: что больше — исходник
const MAX_EVENTS: usize = 400;
const MAX_LANES: usize = 20;
const MAX_CELLS: usize = 120_000;
/// колонок между соседними событиями
const COL_GAP: usize = 4;
/// рядов между полосами веток
const LANE_GAP: usize = 3;
/// левое поле: под имя главной ветки
const MARGIN: usize = 6;

/// вид коммита: обычный, вычеркнутый (`type: REVERSE`), выделенный
/// (`type: HIGHLIGHT`), слияние
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    Normal,
    Reverse,
    Highlight,
}

pub(crate) enum Event {
    /// коммит на полосе
    Commit {
        lane: usize,
        kind: Kind,
        id: Option<String>,
        tag: Option<String>,
    },
    /// слияние ветки `from` в полосу `lane`
    Merge {
        lane: usize,
        from: usize,
        kind: Kind,
        id: Option<String>,
        tag: Option<String>,
    },
    /// ветвление: полоса `lane` отходит от полосы `parent`
    Branch { lane: usize, parent: usize },
}

pub(crate) struct Diagram {
    /// имена полос по индексу (главная — первая)
    pub lanes: Vec<String>,
    pub(crate) events: Vec<Event>,
}

pub(crate) fn parse(src: &str) -> Option<Diagram> {
    let mut ids = HashMap::new();
    ids.insert("main".to_string(), 0usize);
    let mut b = Builder {
        lanes: vec!["main".to_string()],
        ids,
        events: Vec::new(),
        current: 0,
        headed: false,
    };
    for line in src.lines() {
        let raw = line.trim();
        if raw.is_empty() || raw.starts_with("%%") {
            continue;
        }
        if !b.headed {
            if !raw.eq_ignore_ascii_case("gitgraph") {
                return None;
            }
            b.headed = true;
            continue;
        }
        b.line(raw)?;
    }
    if !b.headed {
        return None;
    }
    Some(Diagram {
        lanes: b.lanes,
        events: b.events,
    })
}

struct Builder {
    lanes: Vec<String>,
    ids: HashMap<String, usize>,
    events: Vec<Event>,
    current: usize,
    headed: bool,
}

impl Builder {
    fn line(&mut self, raw: &str) -> Option<()> {
        let ch: Vec<char> = raw.chars().collect();
        let mut lx = Lexer::new(&ch);
        if lx.keyword("commit") {
            let (id, tag, kind) = self.options(&mut lx)?;
            self.events.push(Event::Commit {
                lane: self.current,
                kind,
                id,
                tag,
            });
            return self.limit();
        }
        if lx.keyword("merge") {
            lx.sp();
            let name = lx.word();
            let from = *self.ids.get(&name.to_lowercase())?;
            if from == self.current {
                return None;
            }
            let (id, tag, kind) = self.options(&mut lx)?;
            self.events.push(Event::Merge {
                lane: self.current,
                from,
                kind,
                id,
                tag,
            });
            let _ = kind;
            return self.limit();
        }
        if lx.keyword("branch") {
            lx.sp();
            let name = lx.word();
            // `order: N` (порядок стека) не поддержан — мусор в хвосте
            lx.sp();
            if name.is_empty() || lx.peek().is_some() {
                return None;
            }
            if self.lanes.len() >= MAX_LANES || self.ids.contains_key(&name.to_lowercase()) {
                return None;
            }
            let lane = self.lanes.len();
            self.lanes.push(name.clone());
            self.ids.insert(name.to_lowercase(), lane);
            let parent = self.current;
            self.events.push(Event::Branch { lane, parent });
            self.current = lane;
            return self.limit();
        }
        if lx.keyword("checkout") || lx.keyword("switch") {
            lx.sp();
            let name = lx.word();
            lx.sp();
            if name.is_empty() || lx.peek().is_some() {
                return None;
            }
            self.current = *self.ids.get(&name.to_lowercase())?;
            return Some(());
        }
        // cherry-pick и незнакомое — исходник
        None
    }

    fn limit(&self) -> Option<()> {
        if self.events.len() >= MAX_EVENTS {
            return None;
        }
        Some(())
    }

    /// опции `ключ: значение` — значения в кавычках или словом
    fn options(&mut self, lx: &mut Lexer) -> Option<(Option<String>, Option<String>, Kind)> {
        let mut id = None;
        let mut tag = None;
        let mut kind = Kind::Normal;
        loop {
            lx.sp();
            match lx.peek() {
                None | Some(';') => break,
                _ => {}
            }
            let key = lx.word();
            if key.is_empty() || !lx.eat(':') {
                return None;
            }
            lx.sp();
            let value = if lx.peek() == Some('"') {
                lx.i += 1;
                lx.until("\"")?.to_string()
            } else {
                lx.word()
            };
            lx.sp();
            match key.to_lowercase().as_str() {
                "id" => id = Some(clean_label(&value)),
                "tag" => tag = Some(clean_label(&value)),
                "type" => {
                    kind = match value.to_lowercase().as_str() {
                        "normal" => Kind::Normal,
                        "reverse" => Kind::Reverse,
                        "highlight" => Kind::Highlight,
                        _ => return None,
                    }
                }
                _ => return None,
            }
        }
        Some((id, tag, kind))
    }
}

// ---------------------------------------------------------------- раскладка

/// полоса или дуга: (ряд|колонка, от, до)
pub(crate) type Seg = (isize, isize, isize);

/// (колонка, ряд) кружка по событию-коммиту; полосы: (ряд, x0, x1);
/// дуги слияний: (колонка, полоса источника, полоса приёмника) индексами
struct Layout {
    w: usize,
    h: usize,
    /// точки: (колонка, ряд, номер события) — номер нужен, чтобы кружок и
    /// подпись совпадали со своим коммитом: zip по порядку сдвигал типы
    /// и терял слияние на branch-событии (D02)
    dots: Vec<(isize, isize, usize)>,
    lanes: Vec<Seg>,
    arcs: Vec<(isize, usize, usize)>,
}

fn layout_of(d: &Diagram, roomy: bool) -> Option<Layout> {
    let col_gap = if roomy { COL_GAP + 2 } else { COL_GAP };
    let lane_gap = (if roomy { LANE_GAP + 2 } else { LANE_GAP }) as isize;
    let mut col = MARGIN;
    // полоса: первая и последняя занятая колонка; !0 — полоса пуста
    let mut span = vec![(!0usize, 0usize); d.lanes.len()];
    let mut dots = Vec::new();
    let mut arcs = Vec::new();
    let top = 2isize;
    // последняя точка: колонка и полоса её подписи — шаг до следующей
    // точки держит соседние подписи от слияния (D02)
    let mut prev_dot: Option<(usize, usize)> = None;
    for (ei, e) in d.events.iter().enumerate() {
        let band = band_of(e);
        if let Some((px, pb)) = prev_dot {
            col = col.max(px + pb + band + 1);
        }
        match e {
            Event::Commit { lane, .. } => {
                touch(&mut span[*lane], col);
                dots.push((col as isize, top + *lane as isize * lane_gap, ei));
                prev_dot = Some((col, band));
                col += col_gap;
            }
            Event::Merge { lane, from, .. } => {
                touch(&mut span[*lane], col);
                dots.push((col as isize, top + *lane as isize * lane_gap, ei));
                // дуга приходит с полосы источника колонкой раньше и
                // спускается в самый кружок слияния
                touch(&mut span[*from], col - 1);
                arcs.push(((col - 1) as isize, *from, *lane));
                prev_dot = Some((col, band));
                col += col_gap;
            }
            Event::Branch { lane, parent } => {
                touch(&mut span[*lane], col);
                // полоса родителя доходит до точки ветвления
                touch(&mut span[*parent], col);
                arcs.push((col as isize, *parent, *lane));
                col += col_gap / 2;
            }
        }
    }
    let rows = d.lanes.len().max(1);
    let h = (top + (rows - 1) as isize * lane_gap + 3) as usize;
    let w = col + 2;
    let lanes = span
        .iter()
        .enumerate()
        .map(|(i, &(lo, hi))| (top + i as isize * lane_gap, lo as isize, hi as isize))
        .collect();
    Some(Layout {
        w,
        h,
        dots,
        lanes,
        arcs,
    })
}

/// полоса подписи точки: полуширина идентификатора или тега
fn band_of(e: &Event) -> usize {
    match e {
        Event::Commit { id, tag, .. } | Event::Merge { id, tag, .. } => {
            let w = id
                .as_deref()
                .map(str_width)
                .unwrap_or(0)
                .max(tag.as_deref().map(str_width).unwrap_or(0));
            (w + 1) / 2
        }
        Event::Branch { .. } => 0,
    }
}

fn touch(span: &mut (usize, usize), col: usize) {
    span.0 = span.0.min(col);
    span.1 = span.1.max(col);
}

fn glyph(kind: Kind) -> char {
    match kind {
        Kind::Normal => '●',
        Kind::Reverse => '○',
        Kind::Highlight => '◎',
    }
}

// ---------------------------------------------------------------- рисунок

pub(crate) fn draw(
    d: &Diagram,
    width: usize,
    look: layout::Look<'_>,
    roomy: bool,
) -> Option<Output> {
    let lay = layout_of(d, roomy)?;
    if lay.w > width {
        return None;
    }
    let brief = super::surface::brief(look, MAX_CELLS);
    brief.draw(
        lay.w,
        lay.h,
        |cv| lines(d, &lay, cv),
        |r| geom(d, &lay, r),
        |g, ink| signs(d, &lay, g, ink),
    )
}

/// полосы и дуги: общие для знаков и пикселей
fn lanes_and_arcs(lay: &Layout) -> (Vec<Seg>, Vec<Seg>) {
    let lanes = lay
        .lanes
        .iter()
        .filter_map(|&(row, x0, x1)| (x0 != !0isize && x1 >= x0).then_some((row, x0, x1)))
        .collect();
    let arcs = lay
        .arcs
        .iter()
        .filter_map(|&(x, from, lane)| {
            let r0 = lay.lanes[from].0;
            let r1 = lay.lanes[lane].0;
            (r0 != r1).then_some((x, r0, r1))
        })
        .collect();
    (lanes, arcs)
}

fn lines(d: &Diagram, lay: &Layout, cv: &mut Canvas) {
    let (lanes, arcs) = lanes_and_arcs(lay);
    for (row, x0, x1) in &lanes {
        cv.hline(*x0, *x1, *row, Stroke::Solid);
    }
    for (x, from, to) in &arcs {
        cv.vline(*x, *from.min(to), *from.max(to), Stroke::Solid);
    }
    for (x, y, ch) in commit_glyphs(d, lay) {
        cv.put(x, y, ch, Pen::Line);
    }
    for (x, y, text) in texts(d, lay) {
        cv.text(x, y, &text, Pen::Text);
    }
}

fn geom(d: &Diagram, lay: &Layout, r: &mut dyn Raster) {
    let (lanes, arcs) = lanes_and_arcs(lay);
    for (row, x0, x1) in &lanes {
        let row = *row;
        r.line(
            ((*x0) as f32 + 0.5, 2.0 * row as f32 + 1.0),
            ((*x1) as f32 + 0.5, 2.0 * row as f32 + 1.0),
        );
    }
    for (x, from, to) in &arcs {
        let (from, to) = (*from, *to);
        r.line(
            ((*x) as f32 + 0.5, 2.0 * from as f32 + 1.0),
            ((*x) as f32 + 0.5, 2.0 * to as f32 + 1.0),
        );
    }
    let _ = d;
}

fn signs(d: &Diagram, lay: &Layout, g: &mut Grid, ink: &Inks) {
    let plain = Style::default();
    let line = Style::default().with_color(ink.line.0, ink.line.1, ink.line.2);
    for (x, y, ch) in commit_glyphs(d, lay) {
        g.text(x, y, &ch.to_string(), line);
    }
    for (x, y, text) in texts(d, lay) {
        g.text(x, y, &text, plain);
    }
}

/// кружки коммитов и слияний: каждый — у своего события по event_idx
fn commit_glyphs(d: &Diagram, lay: &Layout) -> Vec<(isize, isize, char)> {
    lay.dots
        .iter()
        .filter_map(|&(x, y, ei)| match &d.events[ei] {
            Event::Commit { kind, .. } | Event::Merge { kind, .. } => Some((x, y, glyph(*kind))),
            Event::Branch { .. } => None,
        })
        .collect()
}

/// подписи: идентификатор над кружком, тег под ним, имена веток у начала
/// полосы
fn texts(d: &Diagram, lay: &Layout) -> Vec<(isize, isize, String)> {
    let mut out = Vec::new();
    for &(x, y, ei) in &lay.dots {
        match &d.events[ei] {
            Event::Commit { id, tag, .. } | Event::Merge { id, tag, .. } => {
                if let Some(id) = id {
                    out.push((x - str_width(id) as isize / 2, y - 1, id.clone()));
                }
                if let Some(tag) = tag {
                    out.push((x - str_width(tag) as isize / 2, y + 1, tag.clone()));
                }
            }
            Event::Branch { .. } => {}
        }
    }
    for (i, name) in d.lanes.iter().enumerate() {
        let (row, x0, _x1) = lay.lanes[i];
        if x0 == !0isize {
            continue;
        }
        out.push((x0 - str_width(name) as isize - 1, row, name.clone()));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parsed(src: &str) -> Diagram {
        parse(src).expect("граф разобран")
    }

    #[test]
    fn branches_commits_and_merges() {
        let d = parsed(
            "gitGraph\n  commit id: \"A\"\n  branch develop\n  checkout develop\n  commit\n  checkout main\n  merge develop id: \"M1\"\n  commit\n",
        );
        assert_eq!(d.lanes, ["main", "develop"]);
        // коммит, branch, коммит develop, слияние, коммит main;
        // checkout — не событие
        assert_eq!(d.events.len(), 5);
        let merges = d
            .events
            .iter()
            .filter(|e| matches!(e, Event::Merge { .. }))
            .count();
        assert_eq!(merges, 1);
    }

    #[test]
    fn commit_kinds() {
        let d = parsed("gitGraph\n  commit type: REVERSE\n  commit type: HIGHLIGHT\n  commit\n");
        let kinds: Vec<Kind> = d
            .events
            .iter()
            .filter_map(|e| match e {
                Event::Commit { kind, .. } => Some(*kind),
                _ => None,
            })
            .collect();
        assert_eq!(kinds, [Kind::Reverse, Kind::Highlight, Kind::Normal]);
    }

    #[test]
    fn id_and_tag_are_kept() {
        let d = parsed("gitGraph\n  commit id: \"A\" tag: \"v1.0\"\n");
        match &d.events[0] {
            Event::Commit { id, tag, .. } => {
                assert_eq!(id.as_deref(), Some("A"));
                assert_eq!(tag.as_deref(), Some("v1.0"));
            }
            _ => panic!("не коммит"),
        }
    }

    #[test]
    fn unknown_branch_and_merge_into_self() {
        // checkout неизвестной ветки
        assert!(parse("gitGraph\n  checkout develop\n").is_none());
        // слияние само в себя
        assert!(parse("gitGraph\n  merge main\n").is_none());
        // branch без имени
        assert!(parse("gitGraph\n  branch\n").is_none());
        // повторное имя ветки
        assert!(parse("gitGraph\n  branch dev\n  branch dev\n").is_none());
        // cherry-pick и незнакомое — исходник
        assert!(parse("gitGraph\n  cherry-pick id: \"x\"\n").is_none());
        assert!(parse("git init\n").is_none());
        // пусто
        assert!(parse("gitGraph\n").unwrap().events.is_empty());
    }

    #[test]
    fn drawn_with_lanes_and_arcs() {
        let d = parsed(
            "gitGraph\n  commit id: \"A\"\n  branch dev\n  checkout dev\n  commit id: \"B\"\n  checkout main\n  merge dev id: \"M\"\n  commit\n",
        );
        let out = draw(&d, 80, layout::Look::Lines, false).expect("нарисован");
        let Output::Rows(picture) = out else {
            panic!("знаковый путь");
        };
        let rows: Vec<String> = picture
            .iter()
            .map(|r| r.iter().map(|(_, t)| t.as_str()).collect())
            .collect();
        let text = rows.join("\n");
        // полосы обе ветки, кружки, дуга слияния, подписи
        assert!(text.contains('●'), "{text}");
        assert!(text.contains("main") && text.contains("dev"), "{text}");
        assert!(
            text.contains('A') && text.contains('B') && text.contains('M'),
            "{text}"
        );
    }

    #[test]
    fn too_wide_is_source() {
        let many: String = (0..30).map(|_| "commit\n".to_string()).collect();
        let d = parse(&format!("gitGraph\n{many}")).unwrap();
        assert!(draw(&d, 40, layout::Look::Lines, false).is_none());
    }

    /// кружок и подпись у СВОЕЙ точки: zip по порядку сдвигал типы на
    /// branch-событии и терял слияние (D02)
    #[test]
    fn glyph_and_label_match_their_event() {
        let d = parsed(
            "gitGraph\n  commit id: \"A\"\n  branch dev\n  commit id: \"B\" type: REVERSE\n  checkout main\n  merge dev id: \"C\" type: HIGHLIGHT\n",
        );
        let out = draw(&d, 80, layout::Look::Lines, false).expect("нарисован");
        let Output::Rows(picture) = out else {
            panic!("знаковый путь");
        };
        let rows: Vec<String> = picture
            .iter()
            .map(|r| r.iter().map(|(_, t)| t.as_str()).collect())
            .collect();
        let text = rows.join("\n");
        // три кружка трёх видов, каждый по одному разу
        assert_eq!(text.matches('●').count(), 1, "A: {text}");
        assert_eq!(text.matches('○').count(), 1, "B вычеркнутый: {text}");
        assert_eq!(text.matches('◎').count(), 1, "C выделенный: {text}");
        // полоса коммита = полоса его имени: ○ (B) на dev, ● и ◎ на main
        let row_of = |ch: char| rows.iter().position(|r| r.contains(ch)).expect("кружок");
        let lane_row = |name: &str| rows.iter().position(|r| r.contains(name)).expect("полоса");
        assert_eq!(row_of('○'), lane_row("dev"), "B на полосе dev");
        assert_eq!(row_of('●'), lane_row("main"), "A на полосе main");
        assert_eq!(row_of('◎'), lane_row("main"), "C на полосе main");
        for label in ["A", "B", "C"] {
            assert!(text.contains(label), "подпись {label}: {text}");
        }
    }

    /// шаг между точками по полуширинам подписей: соседние id не сливаются (D02)
    #[test]
    fn id_labels_do_not_merge() {
        let d = parsed(
            "gitGraph\n  commit id: \"first\"\n  commit id: \"second\"\n  commit id: \"third\"\n",
        );
        let out = draw(&d, 80, layout::Look::Lines, false).expect("нарисован");
        let Output::Rows(picture) = out else {
            panic!("знаковый путь");
        };
        let rows: Vec<String> = picture
            .iter()
            .map(|r| r.iter().map(|(_, t)| t.as_str()).collect())
            .collect();
        // строка идентификаторов: ровно три отдельных слова
        let ids: Vec<&str> = rows[1].split_whitespace().collect();
        assert_eq!(ids, ["first", "second", "third"], "{:?}", rows[1]);
    }

    #[test]
    fn limits() {
        let many: String = (0..MAX_EVENTS + 1).map(|_| "commit\n").collect();
        assert!(parse(&format!("gitGraph\n{many}")).is_none());
    }
}
