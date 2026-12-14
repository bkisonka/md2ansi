//! Пиксельный рисунок диаграммы: суб-пиксели терминала.
//!
//! Клетка — `cw × ch` физических пикселей (размер отчечивает терминал);
//! вся геометрия — контуры фигур, рёбра, наконечники — rasterизуется в эти
//! пиксели со сглаживанием и передаётся терминалу картинкой (graphics
//! protocol: APC-последовательности `ESC _ G …`). Фон прозрачен: подложек
//! нет, только цветные линии. Геометрия
//! задаётся в единицах рисунка: клетка по горизонтали, её половина по
//! вертикали, — на экране единица выходит одинаковой по обеим осям.

use std::f32::consts::TAU;

use super::canvas::Stroke;
use super::Raster;

/// холст `w × h` клеток по `cw × ch` физических пикселей в клетке
pub(crate) struct Bitmap {
    cw: f32,
    ch: f32,
    /// ширина и высота в пикселях
    pub px_w: usize,
    pub px_h: usize,
    /// RGBA, фон прозрачный
    px: Vec<u8>,
    /// цвет линий
    colour: (u8, u8, u8),
}

/// потолок канвы в байтах RGBA: переполнение (32-битные цели) и гигантские
/// клетки — не паника на выделении, а канва с подобранной клеткой
const MAX_BYTES: usize = 512 * 1024 * 1024;

impl Bitmap {
    pub(crate) fn new(w: usize, h: usize, cell: (u16, u16)) -> Self {
        let mut cw = usize::from(cell.0.max(1));
        let mut ch = usize::from(cell.1.max(1));
        // w*h у канвы раскладки ограничен MAX_CELLS, но клетка приходит от
        // терминала: подгоняем её так, чтобы произведение осталось в
        // потолке (и в usize на 32-битных целях)
        let area = w.max(1).saturating_mul(h.max(1));
        let cap = (MAX_BYTES / 4 / area).max(1);
        let scale = cw.saturating_mul(ch);
        if scale > cap {
            let side = (cap as f64).sqrt().floor().max(1.0) as usize;
            cw = cw.min(side).max(1);
            ch = ch.min(side).max(1);
        }
        let (px_w, px_h) = (w.saturating_mul(cw), h.saturating_mul(ch));
        let bytes = px_w
            .saturating_mul(px_h)
            .saturating_mul(4)
            .max(px_w.saturating_mul(4) * px_h.max(1));
        Bitmap {
            cw: f32::from(cw as u16).max(1.0),
            ch: f32::from(ch as u16).max(1.0),
            px_w,
            px_h,
            px: vec![0; bytes],
            colour: (235, 235, 235),
        }
    }

    pub(crate) fn ink(&mut self, colour: (u8, u8, u8)) {
        self.colour = colour;
    }

    /// единицы рисунка → пиксели
    fn at(&self, u: (f32, f32)) -> (f32, f32) {
        (u.0 * self.cw, u.1 * self.ch / 2.0)
    }

    /// толщина обычной и жирной линии, в пикселях
    fn solid(&self) -> f32 {
        (self.cw * 0.22).max(1.0)
    }

    fn heavy(&self) -> f32 {
        (self.cw * 0.45).max(2.0)
    }

    /// пиксель поверх с покрытием `cov` (0–255): непрозрачность берётся
    /// наибольшая — линии одного цвета не затемняют друг друга на стыках
    fn blend(&mut self, i: usize, c: (u8, u8, u8), cov: u32) {
        if cov == 0 {
            return;
        }
        let a = &mut self.px[i * 4 + 3];
        if cov as u8 > *a {
            *a = cov as u8;
            self.px[i * 4] = c.0;
            self.px[i * 4 + 1] = c.1;
            self.px[i * 4 + 2] = c.2;
        }
    }

    /// линия заданной толщины по ломаной в единицах; `dash` — клетка
    /// штриха, клетка пробела
    fn stroke(&mut self, pts: &[(f32, f32)], radius: f32, width: f32, dash: bool) {
        if pts.len() < 2 {
            return;
        }
        let pts: Vec<(f32, f32)> = pts.iter().map(|&u| self.at(u)).collect();
        let radius = radius * self.cw;
        let smooth = rounded(&pts, radius);
        let list = if dash {
            dashes(&smooth, self.cw, self.ch, width)
        } else {
            bands(&smooth, width)
        };
        if list.is_empty() {
            return;
        }
        self.bands(&list);
    }

    /// залить полосы одним слоем: покрытие пикселя — максимум по полосам,
    /// поэтому в стыках звеньев линия не темнеет
    fn bands(&mut self, list: &[Band]) {
        let pad = list
            .iter()
            .map(|b| b.width / 2.0 + 1.0)
            .fold(0.0f32, f32::max);
        let (mut x0, mut y0) = (f32::MAX, f32::MAX);
        let (mut x1, mut y1) = (f32::MIN, f32::MIN);
        for b in list {
            (x0, y0) = (x0.min(b.a.0.min(b.b.0)), y0.min(b.a.1.min(b.b.1)));
            (x1, y1) = (x1.max(b.a.0.max(b.b.0)), y1.max(b.a.1.max(b.b.1)));
        }
        let all = (
            (x0 - pad).max(0.0) as usize,
            (y0 - pad).max(0.0) as usize,
            ((x1 + pad).ceil() as usize).min(self.px_w),
            ((y1 + pad).ceil() as usize).min(self.px_h),
        );
        if all.0 >= all.2 || all.1 >= all.3 {
            return;
        }
        let bw = all.2 - all.0;
        let mut cov = vec![0u32; bw * (all.3 - all.1)];
        for b in list {
            let r = b.around();
            let (xa, ya, xb, yb) = (
                r.0.max(all.0),
                r.1.max(all.1),
                r.2.min(all.2),
                r.3.min(all.3),
            );
            for y in ya..yb {
                for x in xa..xb {
                    let k = b.cover(x as f32 + 0.5, y as f32 + 0.5);
                    let i = (y - all.1) * bw + x - all.0;
                    if k > cov[i] {
                        cov[i] = k;
                    }
                }
            }
        }
        let c = self.colour;
        for (i, k) in cov.iter().enumerate() {
            if *k > 0 {
                self.blend((all.1 + i / bw) * self.px_w + all.0 + i % bw, c, *k);
            }
        }
    }

    /// залитый многоугольник в единицах — наконечники стрелок
    fn fill_poly(&mut self, pts: &[(f32, f32)]) {
        const ROWS: u32 = 4;
        let pts: Vec<(f32, f32)> = pts.iter().map(|&u| self.at(u)).collect();
        let (mut x0, mut y0) = (f32::MAX, f32::MAX);
        let (mut x1, mut y1) = (f32::MIN, f32::MIN);
        for &(x, y) in &pts {
            (x0, y0) = (x0.min(x), y0.min(y));
            (x1, y1) = (x1.max(x), y1.max(y));
        }
        let (xa, xb) = (
            (x0.max(0.0) as usize).min(self.px_w),
            ((x1 + 1.0) as usize).min(self.px_w),
        );
        let (ya, yb) = (
            (y0.max(0.0) as usize).min(self.px_h),
            ((y1 + 1.0) as usize).min(self.px_h),
        );
        if xa >= xb || ya >= yb {
            return;
        }
        let mut acc = vec![0u32; xb - xa];
        let mut xs = Vec::with_capacity(pts.len() + 1);
        for y in ya..yb {
            acc.fill(0);
            for k in 0..ROWS {
                let row = y as f32 + (k as f32 + 0.5) / ROWS as f32;
                xs.clear();
                for i in 0..pts.len() {
                    let (a, b) = (pts[i], pts[(i + 1) % pts.len()]);
                    if (a.1 <= row) != (b.1 <= row) {
                        xs.push(a.0 + (row - a.1) / (b.1 - a.1) * (b.0 - a.0));
                    }
                }
                xs.sort_by(|p, q| p.partial_cmp(q).unwrap_or(std::cmp::Ordering::Equal));
                for span in xs.chunks(2) {
                    if let [l, r] = span {
                        let mut x = (*l).max(0.0) as usize;
                        while (x as f32) < *r && x < xb {
                            let piece = r.min(x as f32 + 1.0) - l.max(x as f32);
                            if piece > 0.0 {
                                acc[x - xa] += (piece * 255.0 / ROWS as f32 + 0.5) as u32;
                            }
                            x += 1;
                        }
                    }
                }
            }
            for (i, k) in acc.iter().enumerate() {
                if *k > 0 {
                    self.blend(y * self.px_w + xa + i, self.colour, (*k).min(255));
                }
            }
        }
    }
}

impl Raster for Bitmap {
    fn curve(&mut self, pts: &[(f32, f32)], radius: f32, stroke: Stroke, dash: bool) {
        let width = match stroke {
            Stroke::Thick => self.heavy(),
            _ => self.solid(),
        };
        self.stroke(pts, radius, width, dash);
    }

    fn line(&mut self, a: (f32, f32), b: (f32, f32)) {
        self.stroke(&[a, b], 0.0, self.solid(), false);
    }

    fn outline_rect(&mut self, at: (f32, f32), size: (f32, f32), r: f32) {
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
        self.stroke(&pts, 0.0, self.solid(), false);
    }

    fn outline_oval(&mut self, cx: f32, cy: f32, rx: f32, ry: f32) {
        const STEPS: usize = 64;
        let pts: Vec<(f32, f32)> = (0..=STEPS)
            .map(|k| {
                let a = TAU * k as f32 / STEPS as f32;
                (cx + rx * a.cos(), cy + ry * a.sin())
            })
            .collect();
        self.stroke(&pts, 0.0, self.solid(), false);
    }

    fn outline_poly(&mut self, pts: &[(f32, f32)]) {
        let mut closed = pts.to_vec();
        closed.push(pts[0]);
        self.stroke(&closed, 0.0, self.solid(), false);
    }

    fn arrow_tips(&mut self, pts: &[(f32, f32)], ends: &[bool; 2]) {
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
    fn fill_poly(&mut self, pts: &[(f32, f32)]) {
        Bitmap::fill_poly(self, pts)
    }
}

impl Bitmap {
    /// залить прозрачные пиксели цветом, нарисованные не трогать: живой
    /// экран получает непрозрачный холст (прозрачный фрагмент kitty блендит
    /// с цветом клетки и роняет в сырой знак), а границы содержимого
    /// считаются до заливки
    pub(crate) fn fill_transparent(&mut self, c: (u8, u8, u8)) {
        for i in 0..self.px.len() / 4 {
            if self.px[i * 4 + 3] == 0 {
                self.px[i * 4] = c.0;
                self.px[i * 4 + 1] = c.1;
                self.px[i * 4 + 2] = c.2;
                self.px[i * 4 + 3] = 255;
            }
        }
    }

    /// границы нарисованного: прямоугольник пикселей с непрозрачностью
    pub(crate) fn content_bounds(&self) -> (usize, usize, usize, usize) {
        const VISIBLE: u8 = 5;
        let (w, h) = (self.px_w, self.px_h);
        let mut x0 = w;
        let mut x1 = 0;
        let mut y0 = h;
        let mut y1 = 0;
        for y in 0..h {
            for x in 0..w {
                if self.px[(y * w + x) * 4 + 3] > VISIBLE {
                    x0 = x0.min(x);
                    x1 = x1.max(x + 1);
                    y0 = y0.min(y);
                    y1 = y1.max(y + 1);
                }
            }
        }
        (x0, y0, x1, y1)
    }

    /// обрезать холст до прямоугольника пикселей
    pub(crate) fn crop_to(
        self,
        x0: usize,
        y0: usize,
        x1: usize,
        y1: usize,
    ) -> (Vec<u8>, usize, usize) {
        let w = self.px_w;
        let (tw, th) = (x1 - x0, y1 - y0);
        let mut out = Vec::with_capacity(tw * th * 4);
        for y in y0..y1 {
            let from = (y * w + x0) * 4;
            out.extend_from_slice(&self.px[from..from + tw * 4]);
        }
        (out, tw, th)
    }

    /// залить клетку цветом — под знаком текста на непрозрачном холсте
    pub(crate) fn fill_cell(&mut self, x: usize, y: usize, c: (u8, u8, u8)) {
        let (cw, ch) = (self.cw as usize, self.ch as usize);
        if x >= self.px_w / cw || y >= self.px_h / ch {
            return;
        }
        for py in y * ch..(y + 1) * ch {
            for px in x * cw..(x + 1) * cw {
                let i = (py * self.px_w + px) * 4;
                self.px[i] = c.0;
                self.px[i + 1] = c.1;
                self.px[i + 2] = c.2;
                self.px[i + 3] = 255;
            }
        }
    }

    /// стереть пиксели в клетке — под знаком текста
    pub(crate) fn wipe_cell(&mut self, x: usize, y: usize) {
        let (cw, ch) = (self.cw as usize, self.ch as usize);
        for py in y * ch..(y + 1) * ch {
            for px in x * cw..(x + 1) * cw {
                self.px[(py * self.px_w + px) * 4 + 3] = 0;
            }
        }
    }

    /// треугольник-стрелка: остриё в `at`, смотрит вдоль `d` (в единицах).
    /// Линия кончается на контуре фигуры, остриё стоит на нём
    fn arrow(&mut self, at: (f32, f32), d: (f32, f32)) {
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

    /// содержимое холста по границе прозрачности: RGBA, ширина и высота и
    /// смещение (в пикселях) относительно канвы. Протокол позволяет ставить
    /// картинку со смещением `X/Y` от клетки курсора — обрезка не ломает
    /// выравнивание, а трафик режет в разы
    pub(crate) fn trimmed(
        self,
        extra: Option<(usize, usize, usize, usize)>,
    ) -> (Vec<u8>, usize, usize, usize, usize) {
        const VISIBLE: u8 = 5;
        let (w, h) = (self.px_w, self.px_h);
        let mut x0 = w;
        let mut x1 = 0;
        let mut y0 = h;
        let mut y1 = 0;
        for y in 0..h {
            for x in 0..w {
                if self.px[(y * w + x) * 4 + 3] > VISIBLE {
                    x0 = x0.min(x);
                    x1 = x1.max(x + 1);
                    y0 = y0.min(y);
                    y1 = y1.max(y + 1);
                }
            }
        }
        // знаки текста живут не в пикселях: зарезервированное под них место
        // должно попасть в картинку, иначе подписи выйдут за её край
        if let Some((ex0, ey0, ex1, ey1)) = extra {
            x0 = x0.min(ex0);
            y0 = y0.min(ey0);
            x1 = x1.max(ex1);
            y1 = y1.max(ey1);
        }
        if x0 >= x1 || y0 >= y1 {
            return (Vec::new(), 0, 0, 0, 0);
        }
        // края — по границам клеток: у протокола iTerm2 нет смещений в
        // пикселях, картинка привязывается к клетке курсора
        let (cw, ch) = (self.cw as usize, self.ch as usize);
        let (x0, y0) = (x0 / cw * cw, y0 / ch * ch);
        let (x1, y1) = (
            ((x1 + cw - 1) / cw * cw).min(w),
            ((y1 + ch - 1) / ch * ch).min(h),
        );
        let (tw, th) = (x1 - x0, y1 - y0);
        let mut out = Vec::with_capacity(tw * th * 4);
        for y in y0..y1 {
            let from = (y * w + x0) * 4;
            out.extend_from_slice(&self.px[from..from + tw * 4]);
        }
        (out, tw, th, x0, y0)
    }

    /// проверки растеризатора
    #[cfg(test)]
    pub(crate) fn alpha(&self, x: usize, y: usize) -> u8 {
        self.px[(y * self.px_w + x) * 4 + 3]
    }
}

/// полоса вдоль звена, концы скруглены
struct Band {
    a: (f32, f32),
    b: (f32, f32),
    width: f32,
}

impl Band {
    /// накрывающие полосу пиксели
    fn around(&self) -> (usize, usize, usize, usize) {
        let pad = self.width / 2.0 + 1.0;
        let (x0, x1) = (self.a.0.min(self.b.0) - pad, self.a.0.max(self.b.0) + pad);
        let (y0, y1) = (self.a.1.min(self.b.1) - pad, self.a.1.max(self.b.1) + pad);
        (
            x0.max(0.0) as usize,
            y0.max(0.0) as usize,
            x1.ceil() as usize,
            y1.ceil() as usize,
        )
    }

    /// покрытие пикселя: 0–255
    fn cover(&self, px: f32, py: f32) -> u32 {
        let (dx, dy) = (self.b.0 - self.a.0, self.b.1 - self.a.1);
        let t =
            (((px - self.a.0) * dx + (py - self.a.1) * dy) / (dx * dx + dy * dy)).clamp(0.0, 1.0);
        let d = ((px - self.a.0 - t * dx).powi(2) + (py - self.a.1 - t * dy).powi(2)).sqrt();
        ((self.width / 2.0 + 0.5 - d) * 255.0 + 0.5).clamp(0.0, 255.0) as u32
    }
}

/// полосы звеньев ломаной в пикселях
fn bands(pts: &[(f32, f32)], width: f32) -> Vec<Band> {
    pts.windows(2)
        .filter(|p| far(p[0], p[1]) > 0.0)
        .map(|p| Band {
            a: p[0],
            b: p[1],
            width,
        })
        .collect()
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

/// штрихи: линия идёт клетку и столько же молчит; вдоль вертикали считаются
/// ряды клеток, вдоль горизонтали — столбцы. Первая клетка — штрих
fn dashes(nodes: &[(f32, f32)], cw: f32, ch: f32, width: f32) -> Vec<Band> {
    let mut list = Vec::new();
    let mut on = true;
    for pair in nodes.windows(2) {
        let (a, b) = (pair[0], pair[1]);
        let rows = (b.1 - a.1).abs() >= (b.0 - a.0).abs();
        let (step, axis) = if rows { (ch, 1) } else { (cw, 0) };
        let mut cur = a;
        loop {
            let (c0, c1) = if axis == 1 {
                (cur.1, b.1)
            } else {
                (cur.0, b.0)
            };
            let dir = if c1 > c0 {
                1.0
            } else if c1 < c0 {
                -1.0
            } else {
                0.0
            };
            let mut k = if dir > 0.0 {
                (c0 / step).floor() + 1.0
            } else {
                (c0 / step).ceil() - 1.0
            };
            if (k * step - c0) * dir <= 1e-3 {
                k += dir;
            }
            let t = if dir != 0.0 && (k * step - c0) * dir < (c1 - c0) * dir {
                (k * step - c0) / (c1 - c0)
            } else {
                1.0
            };
            let end = (cur.0 + (b.0 - cur.0) * t, cur.1 + (b.1 - cur.1) * t);
            if on && far(cur, end) > 0.0 {
                list.push(Band {
                    a: cur,
                    b: end,
                    width,
                });
            }
            cur = end;
            if t >= 1.0 {
                break;
            }
            on = !on;
        }
    }
    list
}

fn far(a: (f32, f32), b: (f32, f32)) -> f32 {
    ((b.0 - a.0).powi(2) + (b.1 - a.1).powi(2)).sqrt()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// обрезка: рамка содержимого и смещение от канвы
    #[test]
    fn trimmed_returns_content_bounds() {
        let mut bm = Bitmap::new(10, 4, (10, 20));
        bm.ink((235, 235, 235));
        // фигура целиком во второй и третьей клетках: рамка сглаживания
        // не должна выходить выше границы клетки
        bm.outline_rect((2.5, 3.0), (5.0, 3.0), 0.45);
        let (rgba, w, h, dx, dy) = bm.trimmed(None);
        assert!(w < 100 && h > 40, "{w}×{h}");
        assert_eq!(rgba.len(), w * h * 4);
        // содержимое начинается не с края канвы
        assert!(dx > 0 && dy > 0, "{dx} {dy}");
    }

    /// пустой холст обрезается в ничего
    #[test]
    fn empty_canvas_trims_to_nothing() {
        let (rgba, w, h, dx, dy) = Bitmap::new(5, 3, (10, 20)).trimmed(None);
        assert!(rgba.is_empty() && w == 0 && h == 0 && dx == 0 && dy == 0);
    }

    /// диагональ непрерывна: вдоль неё нет разрывов больше пикселя
    #[test]
    fn diagonal_is_continuous() {
        let mut bm = Bitmap::new(20, 10, (10, 20));
        bm.ink((235, 235, 235));
        // единицы: клетка по x, полклетки по y — крутая диагональ
        bm.curve(&[(1.0, 2.0), (17.0, 15.0)], 0.0, Stroke::Solid, false);
        // идём по линии: в каждом пикселе пути покрытие есть
        let (cw, ch) = (10.0f32, 20.0f32);
        let steps = 200;
        let mut holes = 0;
        for k in 0..=steps {
            let t = k as f32 / steps as f32;
            let (x, y) = (1.0 + t * 16.0, 2.0 + t * 13.0);
            let (px, py) = (x * cw, y * ch / 2.0);
            let (ix, iy) = (px as usize, py as usize);
            if bm.alpha(ix, iy) == 0 {
                holes += 1;
            }
        }
        assert!(holes <= steps / 50, "разрывов {holes}");
    }

    /// фон прозрачен: не нарисованные пиксели — нули во всех каналах
    #[test]
    fn background_is_transparent() {
        let mut bm = Bitmap::new(6, 3, (10, 20));
        bm.ink((200, 200, 200));
        bm.outline_rect((0.5, 1.0), (4.0, 4.0), 0.45);
        for y in 0..bm.px_h {
            for x in 0..bm.px_w {
                let i = (y * bm.px_w + x) * 4;
                let a = bm.px[i + 3];
                if a == 0 {
                    assert!(
                        bm.px[i..i + 3].iter().all(|&v| v == 0),
                        "цвет без непрозрачности"
                    );
                }
            }
        }
    }

    /// жирная линия толще обычной
    #[test]
    fn thick_is_wider() {
        let mut thin = Bitmap::new(6, 3, (10, 20));
        thin.ink((235, 235, 235));
        thin.curve(&[(0.5, 3.0), (5.5, 3.0)], 0.0, Stroke::Solid, false);
        let mut fat = Bitmap::new(6, 3, (10, 20));
        fat.ink((235, 235, 235));
        fat.curve(&[(0.5, 3.0), (5.5, 3.0)], 0.0, Stroke::Thick, false);
        let mass = |bm: &Bitmap| {
            (0..bm.px_h)
                .map(|y| (0..bm.px_w).map(|x| bm.alpha(x, y) as u32).sum::<u32>())
                .sum::<u32>()
        };
        assert!(
            mass(&fat) > mass(&thin) * 2,
            "{} vs {}",
            mass(&fat),
            mass(&thin)
        );
    }

    /// фигуры рисуются тем же кодом геометрии
    #[test]
    fn shapes_draw_their_contours() {
        use super::super::flow::Shape;
        for form in [
            Shape::Rect,
            Shape::Rounded,
            Shape::Stadium,
            Shape::Decision,
            Shape::Hexagon,
            Shape::Cylinder,
        ] {
            let mut bm = Bitmap::new(14, 9, (10, 20));
            bm.ink((235, 235, 235));
            super::super::shape(&mut bm, 1, 1, 11, 7, form);
            let lit = (0..bm.px_h)
                .map(|y| (0..bm.px_w).filter(|&x| bm.alpha(x, y) > 0).count())
                .sum::<usize>();
            assert!(lit > 40, "{form:?}: {lit} пикселей");
        }
    }
}
