//! Канва диаграмм: сетка клеток терминала.
//!
//! Линии — псевдографика со слиянием: клетка помнит, с каких сторон в неё
//! приходят линии, и глиф выбирается по этому набору. Угол, T-стык и крест
//! получаются сами, когда две линии встречаются в одной клетке, — рисующий
//! задаёт только отрезки. Текст кладётся поверх линий; широкий символ
//! занимает две клетки, объединяющий дописывается к предыдущей. Готовые
//! строки — отрезки «стиль + текст»; профиль (цвета или ни одного escape-
//! байта) применяет рендерер.

use crate::ansi::Style;
use crate::width::char_width;

/// Чем рисуется клетка — роль, из которой рождается стиль.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Pen {
    /// линия ребра и рамка узла
    Line,
    /// текст в узле
    Text,
    /// подпись ребра
    Label,
    /// заголовок подграфа
    Title,
}

impl Pen {
    fn style(self) -> Style {
        match self {
            Pen::Line => Style::border(),
            Pen::Text => Style::default(),
            Pen::Label => Style::default().with_italic(),
            Pen::Title => Style::default().with_bold(),
        }
    }
}

/// Стороны клетки.
pub(crate) const N: u8 = 1;
pub(crate) const E: u8 = 2;
pub(crate) const S: u8 = 4;
pub(crate) const W: u8 = 8;

// готовые наборы сторон — в образце `match` запись `N | E` означает «или N,
// или E», поэтому комбинации носят имена
const NS: u8 = N | S;
const EW: u8 = E | W;
const NE: u8 = N | E;
const NW: u8 = N | W;
const SE: u8 = S | E;
const SW: u8 = S | W;
const NSE: u8 = N | S | E;
const NSW: u8 = N | S | W;
const NEW: u8 = N | E | W;
const SEW: u8 = S | E | W;

/// Стиль линии.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Stroke {
    Solid,
    /// `╌` и `╎`, углы скруглены
    Dotted,
    /// `═` и `║`
    Thick,
}

const EMPTY: u8 = 0;
const LINE: u8 = 1;
/// отдельный знак: наконечник стрелки, скобка фигуры, буква
const GLYPH: u8 = 2;
/// правая половина широкого символа
const TAIL: u8 = 3;

#[derive(Clone, Copy)]
struct Cell {
    ch: char,
    pen: Pen,
    kind: u8,
    stroke: Stroke,
    arms: u8,
    /// индекс в `Canvas::extra` + 1; 0 — клетка из одного знака
    ext: u32,
}

const BLANK: Cell = Cell {
    ch: ' ',
    pen: Pen::Text,
    kind: EMPTY,
    stroke: Stroke::Solid,
    arms: 0,
    ext: 0,
};

pub(crate) struct Canvas {
    pub w: usize,
    pub h: usize,
    cells: Vec<Cell>,
    /// знаки, не поместившиеся в одну клетку: объединяющие и всё, что внесло
    /// их в хвосте широкого символа
    extra: Vec<String>,
}

impl Canvas {
    pub(crate) fn new(w: usize, h: usize) -> Self {
        Canvas {
            w,
            h,
            cells: vec![BLANK; w * h],
            extra: Vec::new(),
        }
    }

    fn idx(&self, x: isize, y: isize) -> Option<usize> {
        if x < 0 || y < 0 || x as usize >= self.w || y as usize >= self.h {
            return None;
        }
        Some(y as usize * self.w + x as usize)
    }

    /// клетка пуста (за краями — тоже свободно)
    pub(crate) fn blank(&self, x: isize, y: isize) -> bool {
        self.idx(x, y).map_or(true, |i| self.cells[i].kind == EMPTY)
    }

    /// прямоугольник целиком внутри канвы и пуст. За краями место «свободным»
    /// не считается: кратность связи, уложенная за границу, рисовалась
    /// частично или не рисовалась вовсе
    pub(crate) fn blank_rect(&self, x: isize, y: isize, w: usize, h: usize) -> bool {
        if x < 0 || y < 0 {
            return false;
        }
        let (Some(xe), Some(ye)) = (x.checked_add(w as isize), y.checked_add(h as isize)) else {
            return false;
        };
        if xe > self.w as isize || ye > self.h as isize {
            return false;
        }
        for yy in y..ye {
            for xx in x..xe {
                if !self.blank(xx, yy) {
                    return false;
                }
            }
        }
        true
    }

    /// линия приходит в клетку с этих сторон; встречные линии сливаются
    /// в один глиф, стиль клетки задаёт та, что пришла первой
    pub(crate) fn mark(&mut self, x: isize, y: isize, arms: u8, st: Stroke) {
        if arms == 0 {
            return;
        }
        if let Some(i) = self.idx(x, y) {
            let c = &mut self.cells[i];
            if c.kind == EMPTY || c.kind == LINE {
                c.kind = LINE;
                if c.arms == 0 {
                    c.stroke = st;
                }
                c.arms |= arms;
                c.pen = Pen::Line;
                c.ch = line_glyph(c.arms, c.stroke);
            }
        }
    }

    /// горизонтальный отрезок; концевые клетки получают плечо только внутрь
    pub(crate) fn hline(&mut self, x1: isize, x2: isize, y: isize, st: Stroke) {
        let (a, b) = (x1.min(x2), x1.max(x2));
        for x in a..=b {
            let mut arms = 0;
            if a == b || x > a {
                arms |= W;
            }
            if a == b || x < b {
                arms |= E;
            }
            self.mark(x, y, arms, st);
        }
    }

    /// сторона фигуры, на конце которой скобка или скругление: у крайних
    /// клеток оба плеча, знак угла ложится поверх
    pub(crate) fn rule(&mut self, x1: isize, x2: isize, y: isize, st: Stroke) {
        for x in x1.min(x2)..=x1.max(x2) {
            self.mark(x, y, E | W, st);
        }
    }

    /// то же по вертикали: сторона фигуры, на конце которой скобка или знак угла
    pub(crate) fn vrule(&mut self, x: isize, y1: isize, y2: isize, st: Stroke) {
        for y in y1.min(y2)..=y1.max(y2) {
            self.mark(x, y, N | S, st);
        }
    }

    /// продолжить линию в клетке вверх/вниз/вбок: узлы без рамки (точка
    /// вертикальный отрезок
    pub(crate) fn vline(&mut self, x: isize, y1: isize, y2: isize, st: Stroke) {
        let (a, b) = (y1.min(y2), y1.max(y2));
        for y in a..=b {
            let mut arms = 0;
            if a == b || y > a {
                arms |= N;
            }
            if a == b || y < b {
                arms |= S;
            }
            self.mark(x, y, arms, st);
        }
    }

    /// ломаная с прямыми углами; соседние точки лежат на одной оси
    pub(crate) fn path(&mut self, pts: &[(isize, isize)], st: Stroke) {
        for seg in pts.windows(2) {
            let ((x1, y1), (x2, y2)) = (seg[0], seg[1]);
            if x1 == x2 && y1 == y2 {
                continue;
            }
            if y1 == y2 {
                self.hline(x1, x2, y1, st);
            } else {
                self.vline(x1, y1, y2, st);
            }
        }
    }

    /// угол ломаной — скруглённый, если в клетке нет других линий
    pub(crate) fn soften(&mut self, x: isize, y: isize) {
        let Some(i) = self.idx(x, y) else {
            return;
        };
        let c = self.cells[i];
        if c.kind != LINE || c.stroke != Stroke::Solid {
            return;
        }
        // `┌` соединяет юг и восток — скругление `╭` то же
        let ch = match c.arms {
            SE => '╭',
            SW => '╮',
            NE => '╰',
            NW => '╯',
            _ => return,
        };
        self.put(x, y, ch, Pen::Line);
    }

    /// отдельный знак поверх всего; линии эту клетку больше не меняют
    pub(crate) fn put(&mut self, x: isize, y: isize, ch: char, pen: Pen) {
        if let Some(i) = self.idx(x, y) {
            self.cells[i] = Cell {
                ch,
                pen,
                kind: GLYPH,
                stroke: Stroke::Solid,
                arms: 0,
                ext: 0,
            };
        }
    }

    /// текст слева направо
    pub(crate) fn text(&mut self, x: isize, y: isize, s: &str, pen: Pen) {
        let mut col = x;
        // последний видимый глиф: объединяющий знак клеится к НЕМУ, а не к
        // клетке слева от курсора — у широкого глифа слева хвостовая клетка,
        // и диакритика терялась
        let mut last_head: Option<isize> = None;
        for ch in s.chars() {
            if ch.is_control() {
                continue;
            }
            let cw = char_width(ch);
            match cw {
                0 => {
                    if let Some(head) = last_head {
                        self.append(head, y, ch);
                    }
                }
                1 => {
                    self.put(col, y, ch, pen);
                    last_head = Some(col);
                }
                _ => {
                    self.put(col, y, ch, pen);
                    last_head = Some(col);
                    if let Some(i) = self.idx(col + 1, y) {
                        self.cells[i] = Cell {
                            kind: TAIL,
                            ..BLANK
                        };
                    }
                }
            }
            col += cw as isize;
        }
    }

    fn append(&mut self, x: isize, y: isize, ch: char) {
        let Some(i) = self.idx(x, y) else {
            return;
        };
        if self.cells[i].kind != GLYPH {
            return;
        }
        let slot = if self.cells[i].ext == 0 {
            self.extra.push(String::new());
            self.extra.len() - 1
        } else {
            self.cells[i].ext as usize - 1
        };
        self.cells[i].ext = slot as u32 + 1;
        self.extra[slot].push(ch);
    }

    /// готовые строки: отрезки «стиль + текст»; хвостовые пробелы опущены.
    /// Ширина текста отрезков — это и есть ширина строки в клетках
    pub(crate) fn rows(&self) -> Vec<Vec<(Style, String)>> {
        let mut rows = Vec::with_capacity(self.h);
        for y in 0..self.h {
            let mut runs: Vec<(Style, String)> = Vec::new();
            // пробелы перед первым знаком строки — отдельный отрезок без стиля
            let mut lead = 0usize;
            for x in 0..self.w {
                let c = &self.cells[y * self.w + x];
                match c.kind {
                    EMPTY => {
                        if runs.is_empty() {
                            lead += 1;
                        } else if let Some(last) = runs.last_mut() {
                            last.1.push(' ');
                        }
                    }
                    // правая половина широкого символа: знак уже занял её
                    TAIL => {}
                    _ => {
                        if lead > 0 {
                            runs.push((Style::default(), " ".repeat(lead)));
                            lead = 0;
                        }
                        let st = c.pen.style();
                        match runs.last_mut() {
                            Some(last) if last.0 == st => last.1.push(c.ch),
                            _ => runs.push((st, c.ch.to_string())),
                        }
                        if c.ext != 0 {
                            runs.last_mut()
                                .unwrap()
                                .1
                                .push_str(&self.extra[c.ext as usize - 1]);
                        }
                    }
                }
            }
            if let Some(last) = runs.last_mut() {
                let keep = last.1.trim_end().len();
                last.1.truncate(keep);
                if last.1.is_empty() {
                    runs.pop();
                }
            }
            rows.push(runs);
        }
        rows
    }
}

/// глиф по набору сторон; имена глифов — подсказка: `┌` — «down and right»,
/// то есть соединяет юг и восток, `┬` — «down and horizontal»
fn line_glyph(arms: u8, st: Stroke) -> char {
    match st {
        Stroke::Dotted => {
            let dotted = match arms {
                EW => Some('╌'),
                NS => Some('╎'),
                NE => Some('╰'),
                NW => Some('╯'),
                SE => Some('╭'),
                SW => Some('╮'),
                N => Some('╵'),
                S => Some('╷'),
                E => Some('╶'),
                W => Some('╴'),
                _ => None,
            };
            // у пунктира нет T-стыков и крестов — они сплошные
            dotted.unwrap_or_else(|| solid_glyph(arms))
        }
        Stroke::Thick => match arms {
            EW => '═',
            NS => '║',
            NE => '╚',
            NW => '╝',
            SE => '╔',
            SW => '╗',
            NSE => '╠',
            NSW => '╣',
            NEW => '╩',
            SEW => '╦',
            _ => solid_glyph(arms),
        },
        Stroke::Solid => solid_glyph(arms),
    }
}

const fn solid_glyph(arms: u8) -> char {
    match arms {
        N => '╵',
        S => '╷',
        E => '╶',
        W => '╴',
        NS => '│',
        EW => '─',
        NE => '└',
        NW => '┘',
        SE => '┌',
        SW => '┐',
        NSE => '├',
        NSW => '┤',
        NEW => '┴',
        SEW => '┬',
        _ => '┼',
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// строки без стилей — так их видит терминал
    fn flat(cv: &Canvas) -> Vec<String> {
        cv.rows()
            .iter()
            .map(|r| r.iter().map(|(_, t)| t.as_str()).collect())
            .collect()
    }

    #[test]
    fn closed_path_is_all_corners() {
        let mut cv = Canvas::new(6, 4);
        cv.path(&[(1, 1), (4, 1), (4, 3), (1, 3), (1, 1)], Stroke::Solid);
        assert_eq!(flat(&cv), ["", " ┌──┐", " │  │", " └──┘"]);
    }

    #[test]
    fn dangling_ends_are_short_stubs() {
        // конец отрезка несёт плечо только внутрь: без встречной линии
        // или рамки узла он короткий
        let mut cv = Canvas::new(6, 5);
        cv.path(&[(0, 1), (3, 1), (3, 3)], Stroke::Solid);
        assert_eq!(flat(&cv), ["", "╶──┐", "   │", "   ╵", ""]);
    }

    #[test]
    fn t_junction_and_cross_merge_from_both_lines() {
        let mut cv = Canvas::new(6, 4);
        cv.hline(0, 4, 2, Stroke::Solid);
        cv.vline(2, 0, 2, Stroke::Solid);
        assert_eq!(flat(&cv), ["  ╷", "  │", "╶─┴─╴", ""]);
        cv.vline(2, 2, 3, Stroke::Solid);
        assert_eq!(flat(&cv), ["  ╷", "  │", "╶─┼─╴", "  ╵"]);
    }

    #[test]
    fn box_border_takes_an_attached_line() {
        // рамка 5×3 и линии: приходит сверху, уходит вниз
        let mut cv = Canvas::new(9, 7);
        cv.hline(2, 6, 2, Stroke::Solid);
        cv.hline(2, 6, 4, Stroke::Solid);
        cv.vline(2, 2, 4, Stroke::Solid);
        cv.vline(6, 2, 4, Stroke::Solid);
        cv.vline(4, 0, 2, Stroke::Solid);
        cv.vline(4, 4, 6, Stroke::Solid);
        assert_eq!(
            flat(&cv),
            [
                "    ╷",
                "    │",
                "  ┌─┴─┐",
                "  │   │",
                "  └─┬─┘",
                "    │",
                "    ╵"
            ]
        );
    }

    #[test]
    fn shape_side_is_a_line_under_its_corner() {
        // сторона фигуры, на конце которой знак: оба плеча на крайних клетках,
        // знак угла ложится поверх, а пришедшая линия сливается с боковиной
        let mut cv = Canvas::new(7, 5);
        cv.vrule(3, 1, 3, Stroke::Solid);
        cv.put(3, 0, '╭', Pen::Line);
        cv.hline(3, 6, 2, Stroke::Solid);
        assert_eq!(flat(&cv), ["   ╭", "   │", "   ├──╴", "   │", ""]);
    }

    #[test]
    fn stroke_styles_keep_their_glyphs() {
        let mut cv = Canvas::new(12, 3);
        cv.path(&[(0, 0), (3, 0), (3, 2), (0, 2), (0, 0)], Stroke::Dotted);
        cv.path(&[(7, 0), (10, 0), (10, 2), (7, 2), (7, 0)], Stroke::Thick);
        assert_eq!(flat(&cv), ["╭╌╌╮   ╔══╗", "╎  ╎   ║  ║", "╰╌╌╯   ╚══╝"]);
        // стык с уже проведённой сплошной линией остаётся сплошным
        let mut cv = Canvas::new(4, 3);
        cv.vline(1, 0, 2, Stroke::Solid);
        cv.hline(0, 3, 1, Stroke::Dotted);
        assert_eq!(flat(&cv), [" ╷", "╶┼╌╴", " ╵"]);
    }

    #[test]
    fn text_ignores_lines_but_keeps_its_cell() {
        let mut cv = Canvas::new(6, 1);
        cv.hline(0, 5, 0, Stroke::Solid);
        cv.text(2, 0, "ok", Pen::Text);
        cv.mark(2, 0, N | S, Stroke::Solid);
        assert_eq!(flat(&cv), ["╶─ok─╴"]);
    }

    #[test]
    fn corner_is_rounded_unless_joined() {
        let mut cv = Canvas::new(9, 4);
        cv.path(&[(0, 2), (3, 2), (3, 0)], Stroke::Solid);
        cv.soften(3, 2);
        assert_eq!(flat(&cv), ["   ╷", "   │", "╶──╯", ""]);
        // в клетке пересечение или T-стык — угол остаётся; скругление
        // кладётся после всех линий: знак не принимает линию, пришедшую позже
        let mut cv = Canvas::new(9, 4);
        cv.path(&[(0, 2), (3, 2), (3, 0)], Stroke::Solid);
        cv.path(&[(0, 0), (6, 0), (6, 2), (3, 2)], Stroke::Solid);
        for (x, y) in [(3, 2), (6, 0), (6, 2)] {
            cv.soften(x, y);
        }
        assert_eq!(flat(&cv), ["╶──┬──╮", "   │  │", "╶──┴──╯", ""]);
        // пунктир скруглён сам, толстая линия — нет
        let mut cv = Canvas::new(5, 3);
        cv.path(&[(0, 2), (2, 2), (2, 0)], Stroke::Thick);
        cv.soften(2, 2);
        assert_eq!(flat(&cv), ["  ╷", "  ║", "╶═╝"]);
    }

    #[test]
    fn put_survives_later_lines() {
        let mut cv = Canvas::new(3, 3);
        cv.put(1, 1, '▼', Pen::Line);
        cv.vline(1, 0, 2, Stroke::Solid);
        assert_eq!(flat(&cv), [" ╷", " ▼", " ╵"]);
    }

    #[test]
    fn wide_char_takes_two_cells_and_combining_joins_previous() {
        let mut cv = Canvas::new(5, 2);
        cv.text(0, 0, "中x", Pen::Text);
        cv.text(0, 1, "e\u{301}x", Pen::Text);
        let rows = cv.rows();
        // три знака, две клетки
        assert_eq!(flat(&cv), ["中x", "e\u{301}x"]);
        assert_eq!(rows[1][0].1.chars().count(), 3);
        assert_eq!(crate::width::str_width(&rows[1][0].1), 2);
    }

    #[test]
    fn out_of_canvas_is_ignored() {
        let mut cv = Canvas::new(4, 2);
        cv.text(-1, 0, "abcdef", Pen::Text);
        cv.mark(9, 9, N, Stroke::Solid);
        cv.put(-2, 0, 'x', Pen::Text);
        assert!(cv.blank(-5, 0));
        assert!(cv.blank_rect(0, 1, 4, 1));
        assert!(!cv.blank_rect(0, 0, 4, 2));
        assert_eq!(flat(&cv), ["bcde", ""]);
    }

    #[test]
    fn rows_carry_style_per_run() {
        let mut cv = Canvas::new(12, 3);
        cv.mark(2, 1, E | W, Stroke::Solid);
        cv.mark(3, 1, E | W, Stroke::Solid);
        cv.text(5, 1, "abc", Pen::Text);
        cv.text(9, 1, "x", Pen::Label);
        let rows = cv.rows();
        assert_eq!(rows.len(), 3);
        assert!(rows[0].is_empty() && rows[2].is_empty());
        assert_eq!(
            rows[1],
            [
                (Style::default(), "  ".to_string()),
                (Style::border(), "── ".to_string()),
                (Style::default(), "abc ".to_string()),
                (Style::default().with_italic(), "x".to_string()),
            ]
        );
        // ширина строки — сумма ширин отрезков, пробелы внутри отрезков
        assert_eq!(
            rows[1]
                .iter()
                .map(|(_, t)| t.chars().count())
                .sum::<usize>(),
            10
        );
    }
}
