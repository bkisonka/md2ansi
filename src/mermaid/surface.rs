//! Общий этаж раскладок без графа: из одной тройки рисовалок — знаковый
//! рисунок, геометрия (Raster) и знаки поверх пикселей — все четыре
//! поверхности: линии псевдографики, точки Брайля, картинка graphics
//! protocol, заполнители живого экрана.

use super::bitmap::Bitmap;
use super::canvas::Canvas;
use super::dots::{Grid, Inks};
use super::layout::{self, Output};
use super::Raster;

/// параметры поверхности: чем рисуем, чернила линий, клетка в пикселях
pub(crate) struct Brief<'a> {
    pub look: layout::Look<'a>,
    /// предел клеток канвы
    pub max_cells: usize,
}

pub(crate) fn brief(look: layout::Look<'_>, max_cells: usize) -> Brief<'_> {
    Brief { look, max_cells }
}

impl Brief<'_> {
    /// четыре поверхности из одной тройки: `lines` — знаковый рисунок,
    /// `geom` — геометрия по Raster (точки и пиксели), `signs` — текст
    /// поверх пикселей
    pub(crate) fn draw(
        &self,
        w: usize,
        h: usize,
        lines: impl FnOnce(&mut Canvas),
        geom: impl FnOnce(&mut dyn Raster),
        signs: impl FnOnce(&mut Grid, &Inks),
    ) -> Option<layout::Output>
    where
        Self: Sized,
    {
        if w == 0 || h == 0 || w.saturating_mul(h) > self.max_cells {
            return None;
        }
        match self.look {
            layout::Look::Lines => {
                let mut cv = Canvas::new(w, h);
                lines(&mut cv);
                Some(Output::Rows(cv.rows()))
            }
            layout::Look::Dots(inks) => {
                let mut g = Grid::new(w, h);
                geom(&mut g);
                signs(&mut g, inks);
                Some(Output::Rows(g.rows(inks.line)))
            }
            layout::Look::Image(inks, cell) => {
                let (g, rgba, px_w, px_h) = pixels(w, h, cell, inks, geom, signs, false)?;
                Some(Output::Image {
                    rgba,
                    cols: w,
                    px_w,
                    px_h,
                    dx: 0,
                    dy: 0,
                    rows: g.rows(inks.line),
                })
            }
            layout::Look::Placeholders(inks, cell) => {
                let (g, rgba, px_w, px_h) = pixels(w, h, cell, inks, geom, signs, true)?;
                let (cells, rgba, pw, ph) = super::layout::placeholder_cells(
                    &g,
                    w,
                    (0, 0, w, h),
                    inks.line,
                    &rgba,
                    (px_w, px_h),
                    cell,
                )?;
                Some(Output::Placeholders {
                    cells,
                    cols: w,
                    rgba,
                    px_w: pw,
                    px_h: ph,
                })
            }
        }
    }
}

/// пиксельная канва: геометрия, знаки; `opaque` — холст под заполнители
/// залит фоном, под картинку знаки стирают пиксели
fn pixels<'b, F, S>(
    w: usize,
    h: usize,
    cell: (u16, u16),
    ink: &'b Inks,
    geom: F,
    signs: S,
    opaque: bool,
) -> Option<(Grid, Vec<u8>, usize, usize)>
where
    F: FnOnce(&mut dyn Raster),
    S: FnOnce(&mut Grid, &'b Inks),
{
    let mut bm = Bitmap::new(w, h, cell);
    bm.ink(ink.line);
    geom(&mut bm);
    let mut g = Grid::new(w, h);
    signs(&mut g, ink);
    if opaque {
        // холст непрозрачен: клетка заполнителя без фона блендится kitty
        // с цветом клетки, и пустое место выходит сырыми знаками
        bm.fill_transparent(ink.bg);
        for (x, y) in g.text_cells() {
            bm.fill_cell(x, y, ink.bg);
        }
    } else {
        // под знаками пикселей не остаётся
        for (x, y) in g.text_cells() {
            bm.wipe_cell(x, y);
        }
    }
    let (px_w, px_h) = (w * usize::from(cell.0), h * usize::from(cell.1));
    let rgba = bm.crop_to(0, 0, px_w, px_h).0;
    Some((g, rgba, px_w, px_h))
}
