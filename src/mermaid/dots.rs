//! Пиксельный движок: рисунок на точечной сетке терминала.
//!
//! Клетка — два на четыре точки (знаки Брайля), это и есть суб-сетка
//! терминала. Вся геометрия — контуры фигур, рёбра, наконечники —
//! rasterизуется в точки непрерывными линиями (Брезенхэм): любые наклоны и
//! скругления выходят на глаз плавными. Никаких подложек: клетка не
//! красится фоном, рисунок — цветные точки и знаки текста поверх.
//!
//! Геометрия задаётся в единицах рисунка: по горизонтали клетка, по
//! вертикали её половина — в точках обе оси по две единицы, так что
//! расстояния в единицах честные (клетка вдвое выше своей ширины).

use std::f32::consts::TAU;

use crate::ansi::Style;

use super::canvas::Stroke;

/// точек на клетку: две по горизонтали, четыре по вертикали
const DX: usize = 2;
const DY: usize = 4;

/// толщина линий в точках: обычная и жирная
pub(crate) const THIN: i32 = 1;
pub(crate) const THICK: i32 = 2;

/// краски схемы под фон терминала: на тёмном линии светлые, на светлом —
/// тёмные. Подложек нет, цвет один — цвет линии
pub(crate) struct Inks {
    pub line: (u8, u8, u8),
    /// фон, из которого выбраны краски: им заливается канва живого экрана
    pub bg: (u8, u8, u8),
}

impl Inks {
    pub(crate) fn new(bg: (u8, u8, u8)) -> Self {
        let lum = (bg.0 as u32 * 299 + bg.1 as u32 * 587 + bg.2 as u32 * 114) / 1000;
        let line = if lum < 128 {
            (235, 235, 235)
        } else {
            (64, 64, 64)
        };
        Inks { line, bg }
    }
}

/// точки Брайля: бит знака → (столбец, ряд) в клетке
const DOTS: [(usize, usize); 8] = [
    (0, 0),
    (0, 1),
    (0, 2),
    (1, 0),
    (1, 1),
    (1, 2),
    (0, 3),
    (1, 3),
];

/// рисунок `w × h` клеток: маски точек и знаки текста
pub(crate) struct Grid {
    w: usize,
    h: usize,
    dots: Vec<u8>,
    /// знак в клетке и его стиль; пустая строка — хвост широкого знака
    text: Vec<Option<(Style, String)>>,
}

impl Grid {
    pub(crate) fn new(w: usize, h: usize) -> Self {
        Grid {
            w,
            h,
            dots: vec![0; w * h],
            text: vec![None; w * h],
        }
    }

    /// зажечь точку `(dx, dy)` сетки; `w` — толщина линии в точках,
    /// `perp` — поперёк ХОДА отрезка (восстанавливается по разности концов).
    /// Раньше перпендикуляр считался от абсолютных координат точки: одна и
    /// та же параллельная линия получала разную толщину в разных местах
    fn dot(&mut self, dx: i32, dy: i32, w: i32, perp: (i32, i32)) {
        if dx < 0 || dy < 0 {
            return;
        }
        let (cx, cy) = (dx as usize / DX, dy as usize / DY);
        if cx >= self.w || cy >= self.h {
            return;
        }
        let (col, row) = (dx as usize % DX, dy as usize % DY);
        let bit = DOTS
            .iter()
            .position(|&(c, r)| c == col && r == row)
            .expect("точка внутри клетки");
        self.dots[cy * self.w + cx] |= 1 << bit;
        // жирная линия — вторая точка поперёк хода
        if w >= THICK {
            self.dot_raw(dx + perp.0, dy + perp.1);
        }
    }

    /// точка без утолщения (для поперечного хода жирной линии)
    fn dot_raw(&mut self, dx: i32, dy: i32) {
        if dx < 0 || dy < 0 {
            return;
        }
        let (cx, cy) = (dx as usize / DX, dy as usize / DY);
        if cx >= self.w || cy >= self.h {
            return;
        }
        let (col, row) = (dx as usize % DX, dy as usize % DY);
        if let Some(bit) = DOTS.iter().position(|&(c, r)| c == col && r == row) {
            self.dots[cy * self.w + cx] |= 1 << bit;
        }
    }

    /// единицы рисунка → точки сетки
    fn at(u: (f32, f32)) -> (i32, i32) {
        (
            (u.0 * DX as f32).round() as i32,
            (u.1 * DX as f32).round() as i32,
        )
    }

    /// непрерывная линия по точкам; `dash` — клетка штриха, клетка пробела
    fn segment(&mut self, a: (i32, i32), b: (i32, i32), w: i32, dash: bool) {
        let (mut x, mut y) = a;
        let (dx, dy) = (b.0 - a.0, b.1 - a.1);
        // поперёк отрезка — один раз на отрезок: толщина не зависит от того,
        // в каком месте схемы отрезок оказался
        let perp = perpendicular(dx, dy);
        let (sx, sy) = (dx.signum(), dy.signum());
        let (adx, ady) = (dx.abs(), dy.abs());
        let mut err = adx - ady;
        // штрих — клетка: вдоль горизонтали две точки, вдоль вертикали четыре
        let len = if adx >= ady { DX } else { DY };
        let mut i = 0usize;
        loop {
            let on = !dash || (i / len) % 2 == 0;
            if on {
                self.dot(x, y, w, perp);
            }
            if x == b.0 && y == b.1 {
                break;
            }
            let e2 = 2 * err;
            if e2 > -ady {
                err -= ady;
                x += sx;
            }
            if e2 < adx {
                err += adx;
                y += sy;
            }
            i += 1;
            if i > (adx + ady) as usize + 1 {
                break;
            }
        }
    }

    /// ломаная в единицах рисунка; углы уже скруглены (`curve`)
    fn polyline(&mut self, pts: &[(f32, f32)], w: i32, dash: bool) {
        for pair in pts.windows(2) {
            let (a, b) = (Self::at(pair[0]), Self::at(pair[1]));
            if a != b {
                self.segment(a, b, w, dash);
            }
        }
    }

    /// кривая по ломаной в единицах: углы скруглены радиусом не больше
    /// `radius`; `dash` — клетка штриха, клетка пробела
    pub(crate) fn curve(&mut self, pts: &[(f32, f32)], radius: f32, w: i32, dash: bool) {
        if pts.len() < 2 {
            return;
        }
        let smooth = rounded(pts, radius);
        self.polyline(&smooth, w, dash);
    }

    /// отрезок в единицах
    pub(crate) fn line(&mut self, a: (f32, f32), b: (f32, f32), w: i32) {
        self.curve(&[a, b], 0.0, w, false);
    }

    /// контур прямоугольника `(x, y, w, h)` в единицах с углами радиуса `r`
    pub(crate) fn outline_rect(&mut self, at: (f32, f32), size: (f32, f32), r: f32) {
        let ((x, y), (w, h)) = (at, size);
        let r = r.min(w / 2.0).min(h / 2.0);
        let (right, low) = (x + w, y + h);
        let mut pts = vec![(x + r, y), (right - r, y)];
        bend(&mut pts, (right - r, y), (right, y), (right, y + r));
        pts.push((right, low - r));
        bend(&mut pts, (right, low - r), (right, low), (right - r, low));
        pts.push((x + r, low));
        bend(&mut pts, (x + r, low), (x, low), (x, low - r));
        pts.push((x, y + r));
        bend(&mut pts, (x, y + r), (x, y), (x + r, y));
        self.curve(&pts, 0.0, THIN, false);
    }

    /// контур овала с центром и полуосями в единицах
    pub(crate) fn outline_oval(&mut self, cx: f32, cy: f32, rx: f32, ry: f32) {
        const STEPS: usize = 48;
        let pts: Vec<(f32, f32)> = (0..=STEPS)
            .map(|k| {
                let a = TAU * k as f32 / STEPS as f32;
                (cx + rx * a.cos(), cy + ry * a.sin())
            })
            .collect();
        self.curve(&pts, 0.0, THIN, false);
    }

    /// замкнутый контур многоугольника с вершинами в единицах
    pub(crate) fn outline_poly(&mut self, pts: &[(f32, f32)]) {
        let mut closed = pts.to_vec();
        closed.push(pts[0]);
        self.curve(&closed, 0.0, THIN, false);
    }

    /// залитый многоугольник в единицах — наконечники стрелок
    pub(crate) fn fill_poly(&mut self, pts: &[(f32, f32)]) {
        let dots: Vec<(f32, f32)> = pts
            .iter()
            .map(|&(x, y)| (x * DX as f32, y * DX as f32))
            .collect();
        let (mut y0, mut y1) = (f32::MAX, f32::MIN);
        for &(x, y) in &dots {
            let _ = x;
            y0 = y0.min(y);
            y1 = y1.max(y);
        }
        for row in (y0.round() as i32)..=(y1.round() as i32) {
            let row = row as f32;
            let mut xs: Vec<f32> = Vec::new();
            for i in 0..dots.len() {
                let (a, b) = (dots[i], dots[(i + 1) % dots.len()]);
                if (a.1 <= row) != (b.1 <= row) {
                    xs.push(a.0 + (row - a.1) / (b.1 - a.1) * (b.0 - a.0));
                }
            }
            xs.sort_by(|p, q| p.partial_cmp(q).unwrap_or(std::cmp::Ordering::Equal));
            for span in xs.chunks(2) {
                if let [l, r] = span {
                    for dx in (*l).ceil() as i32..=(*r).floor() as i32 {
                        self.dot_raw(dx, row as i32);
                    }
                }
            }
        }
    }

    /// треугольник-стрелка: остриё в `at`, смотрит вдоль `d`. Линия кончается
    /// на контуре фигуры, остриё стоит на нём
    pub(crate) fn arrow(&mut self, at: (f32, f32), d: (f32, f32)) {
        let len = (d.0 * d.0 + d.1 * d.1).sqrt();
        if len == 0.0 {
            return;
        }
        let (ux, uy) = (d.0 / len, d.1 / len);
        let base = (at.0 - ux * 1.8, at.1 - uy * 1.8);
        let (nx, ny) = (-uy, ux);
        let hw = 0.9;
        self.fill_poly(&[
            at,
            (base.0 + nx * hw, base.1 + ny * hw),
            (base.0 - nx * hw, base.1 - ny * hw),
        ]);
    }

    /// стрелки на концах линии: где у ребра стоит наконечник — треугольник
    /// по направлению последнего (первого) отрезка
    pub(crate) fn arrow_tips(&mut self, pts: &[(f32, f32)], ends: &[bool; 2]) {
        if pts.len() < 2 {
            return;
        }
        let unit = |a: (f32, f32), b: (f32, f32)| {
            let (dx, dy) = (b.0 - a.0, b.1 - a.1);
            let len = (dx * dx + dy * dy).sqrt();
            (len > 0.0).then(|| (dx / len, dy / len))
        };
        if ends[0] {
            if let Some(d) = unit(pts[1], pts[0]) {
                self.arrow(pts[0], d);
            }
        }
        let n = pts.len() - 1;
        if ends[1] {
            if let Some(d) = unit(pts[n - 1], pts[n]) {
                self.arrow(pts[n], d);
            }
        }
    }

    /// стереть рисунок в клетке: сюда ляжет знак
    fn wipe(&mut self, x: isize, y: isize) {
        if x < 0 || y < 0 || x as usize >= self.w || y as usize >= self.h {
            return;
        }
        self.dots[y as usize * self.w + x as usize] = 0;
    }

    /// знак в клетку `(x, y)` и дальше по строке; объединяющие уходят в
    /// предыдущую клетку, широкий занимает и следующую
    pub(crate) fn text(&mut self, x: isize, y: isize, s: &str, style: Style) {
        let mut col = x;
        // последний видимый глиф: объединяющий знак клеится к НЕМУ —
        // у широкого глифа клетка слева от курсора хвостовая, пустая
        let mut last_head: Option<isize> = None;
        for ch in s.chars() {
            let wide = crate::width::char_width(ch);
            if wide == 0 {
                // перенос строки в заголовке — пробел в той же строке: знак
                // ширины 0 в предыдущую клетку не дописывается, LF рвал рамку
                if ch.is_control() {
                    if ch == '\n' && self.cell(col, y).is_some() {
                        col += 1;
                    }
                    continue;
                }
                if let Some(head) = last_head {
                    if self.cell(head, y).is_some() {
                        let i = self.cell(head, y).unwrap();
                        if let Some((_, t)) = &mut self.text[i] {
                            t.push(ch);
                        }
                    }
                }
                continue;
            }
            if let Some(i) = self.cell(col, y) {
                self.wipe(col, y);
                self.text[i] = Some((style, ch.to_string()));
            }
            last_head = Some(col);
            for k in 1..wide {
                if let Some(i) = self.cell(col + k as isize, y) {
                    self.wipe(col + k as isize, y);
                    self.text[i] = Some((style, String::new()));
                }
            }
            col += wide as isize;
        }
    }

    /// клетки со знаками: по ним стираются пиксели под текстом
    pub(crate) fn text_cells(&self) -> impl Iterator<Item = (usize, usize)> + '_ {
        (0..self.text.len()).filter_map(|i| self.text[i].as_ref().map(|_| (i % self.w, i / self.w)))
    }

    /// знак клетки: стиль и знаки (пустая строка — хвост широкого знака)
    pub(crate) fn sign_at(&self, x: usize, y: usize) -> Option<&(Style, String)> {
        if x >= self.w || y >= self.h {
            return None;
        }
        self.text[y * self.w + x].as_ref()
    }

    fn cell(&self, x: isize, y: isize) -> Option<usize> {
        if x < 0 || y < 0 || x as usize >= self.w || y as usize >= self.h {
            return None;
        }
        Some(y as usize * self.w + x as usize)
    }

    /// готовые строки: точки собираются в знаки Брайля цветом линии, знаки
    /// текста ложатся поверх. Край строки без знаков — не часть рисунка
    pub(crate) fn rows(&self, line: (u8, u8, u8)) -> Vec<Vec<(Style, String)>> {
        let mut rows = Vec::with_capacity(self.h);
        for y in 0..self.h {
            let mut row: Vec<(Style, String)> = Vec::new();
            for x in 0..self.w {
                let i = y * self.w + x;
                let ch: String;
                let st;
                if let Some((style, t)) = &self.text[i] {
                    if t.is_empty() {
                        continue; // хвост широкого знака — занят им
                    }
                    st = *style;
                    ch = t.clone();
                } else if self.dots[i] != 0 {
                    st = Style::default().with_color(line.0, line.1, line.2);
                    let code = 0x2800 + self.dots[i] as u32;
                    ch = char::from_u32(code).expect("знак Брайля").to_string();
                } else {
                    st = Style::default();
                    ch = " ".to_string();
                }
                match row.last_mut() {
                    Some((last, s)) if last == &st => s.push_str(&ch),
                    _ => row.push((st, ch)),
                }
            }
            if let Some((st, s)) = row.last_mut() {
                if st.bg.is_none() {
                    while s.ends_with(' ') {
                        s.pop();
                    }
                }
            }
            if row.last().is_some_and(|(_, s)| s.is_empty()) {
                row.pop();
            }
            rows.push(row);
        }
        while rows.last().is_some_and(|r| r.is_empty()) {
            rows.pop();
        }
        rows
    }
}

/// поперёк хода линии, в точках: у горизонтали — вниз, у вертикали — вправо
fn perpendicular(dx: i32, dy: i32) -> (i32, i32) {
    if dx.abs() >= dy.abs() {
        (0, 1)
    } else {
        (1, 0)
    }
}

/// дуга квадратичной кривой: от `from` через опорную точку `v` к `to`
fn bend(out: &mut Vec<(f32, f32)>, from: (f32, f32), v: (f32, f32), to: (f32, f32)) {
    out.push(from);
    for k in 1..8 {
        let (u, t) = (1.0 - k as f32 / 8.0, k as f32 / 8.0);
        out.push((
            u * u * from.0 + 2.0 * u * t * v.0 + t * t * to.0,
            u * u * from.1 + 2.0 * u * t * v.1 + t * t * to.1,
        ));
    }
    out.push(to);
}

/// ломаная с углами, скруглёнными дугой радиуса не больше `radius` и
/// половины соседних звеньев
fn rounded(pts: &[(f32, f32)], radius: f32) -> Vec<(f32, f32)> {
    let far = |a: (f32, f32), b: (f32, f32)| ((b.0 - a.0).powi(2) + (b.1 - a.1).powi(2)).sqrt();
    let mut out = vec![pts[0]];
    for i in 1..pts.len() - 1 {
        let (a, v, b) = (pts[i - 1], pts[i], pts[i + 1]);
        let (da, db) = ((v.0 - a.0, v.1 - a.1), (b.0 - v.0, b.1 - v.1));
        let (la, lb) = (far(a, v), far(v, b));
        if la == 0.0 || lb == 0.0 {
            continue;
        }
        let r = radius.min(la / 2.0).min(lb / 2.0);
        let turn = da.0 * db.1 - da.1 * db.0;
        if r == 0.0 || turn == 0.0 {
            out.push(v);
            continue;
        }
        bend(
            &mut out,
            (v.0 - da.0 / la * r, v.1 - da.1 / la * r),
            v,
            (v.0 + db.0 / lb * r, v.1 + db.1 / lb * r),
        );
    }
    out.push(pts[pts.len() - 1]);
    out
}

impl super::Raster for Grid {
    fn curve(&mut self, pts: &[(f32, f32)], radius: f32, stroke: Stroke, dash: bool) {
        let w = match stroke {
            Stroke::Thick => THICK,
            _ => THIN,
        };
        self.curve(pts, radius, w, dash);
    }

    fn line(&mut self, a: (f32, f32), b: (f32, f32)) {
        self.line(a, b, THIN);
    }

    fn outline_rect(&mut self, at: (f32, f32), size: (f32, f32), r: f32) {
        self.outline_rect(at, size, r);
    }

    fn outline_oval(&mut self, cx: f32, cy: f32, rx: f32, ry: f32) {
        self.outline_oval(cx, cy, rx, ry);
    }

    fn outline_poly(&mut self, pts: &[(f32, f32)]) {
        self.outline_poly(pts);
    }

    fn arrow_tips(&mut self, pts: &[(f32, f32)], ends: &[bool; 2]) {
        self.arrow_tips(pts, ends);
    }
    fn fill_poly(&mut self, pts: &[(f32, f32)]) {
        Grid::fill_poly(self, pts)
    }
}
