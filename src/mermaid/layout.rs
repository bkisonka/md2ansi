//! Раскладка блок-схемы: слои, порядок, координаты, маршруты рёбер, рисунок.
//!
//! Слои без поиска глобального оптимума: узел лежит ниже самого длинного
//! пути от источников до него; порядок в слое — усреднением по соседям (меньше
//! пересечений); позиция — узел старается встать точно напротив середины
//! соседей, тогда ребро — прямая линия. Рёбра через несколько слоёв несут
//! фиктивные узлы — прямую через слой. Рёбра циклов идут отдельной полосой
//! за правым краем узлов. Всё считается вдоль потока (сверху вниз), а перед
//! рисованием поворачивается под направление схемы.

use std::cell::Cell;
use std::cmp::Reverse;

use crate::ansi::Style;
use crate::width::{char_width, fit_to_width, str_width};

use super::bitmap::Bitmap;
use super::canvas::{Canvas, Pen, Stroke, E, N, S, W};
use super::dots::{self as px, Inks};
use super::flow::{Dir, End, Flow, Shape};
use super::{shape, Raster};

type Line = Vec<(Style, String)>;

/// канва заполнителей: клетки по рядам, пиксели для передачи и смещение
/// обрезки
type PhPic = (Vec<Vec<super::Pc>>, Vec<u8>, usize, usize, usize, usize);

/// бюджет канвы: каждый узел с полными аннотациями стоит сотни клеток, и
/// большой легитимный документ легко запрашивает 150–250 тысяч; патологию
/// отсекает всё ещё жёсткий потолок
const MAX_CELLS: usize = 400_000;
/// подпись узла шире — переносится по словам
const LABEL_WRAP: usize = 24;
const EDGE_WRAP: usize = 16;
const TITLE_WRAP: usize = 24;
/// строк между слоями минимум
const RANK_GAP: usize = 2;
/// клеток между узлами одного слоя и от узла до фиктивного
const NODE_GAP: isize = 4;
const DUMMY_GAP: isize = 2;
/// строк над слоем и под ним, когда там рамка подграфа: заголовок и поля
const FRAME_PAD: usize = 2;
/// предел скругления поворотов ребра, в единицах
const BEND: f32 = 1.0;

/// конец ребра: клетка узла, в которую оно приходит, что там стоит и куда
/// ребро идёт
type Tip = ((isize, isize), End, (isize, isize));

/// чем рисуется раскладка
/// клетки заполнителей, RGBA картинки и её поля в клетках
pub(crate) type PlaceholderParts = (Vec<Vec<super::Pc>>, Vec<u8>, usize, usize);

#[derive(Clone, Copy)]
pub(crate) enum Look<'a> {
    /// линии знаками псевдографики
    Lines,
    /// точками суб-сетки терминала (Брайль)
    Dots(&'a Inks),
    /// суб-пикселями картинки: клетка — `cw × ch` физических пикселей
    Image(&'a Inks, (u16, u16)),
    /// заполнителями живого экрана: картинка на суб-сетке клетки,
    /// знаки текста остаются знаками; идентификатор — для цвета клетки
    Placeholders(&'a Inks, (u16, u16)),
}

/// что вернула раскладка: строки знаков или картинка с текстом поверх
pub(crate) enum Output {
    Rows(Vec<Line>),
    Image {
        rgba: Vec<u8>,
        /// клеток канвы — по ней считается отступ-центрирование
        cols: usize,
        px_w: usize,
        px_h: usize,
        /// смещение содержимого (в пикселях) от клетки курсора
        dx: usize,
        dy: usize,
        rows: Vec<Line>,
    },
    /// канва живого экрана: знак/заполнитель/пусто; передача картинки
    /// строится наверху по размерам и пикселям
    Placeholders {
        cells: Vec<Vec<super::Pc>>,
        cols: usize,
        rgba: Vec<u8>,
        px_w: usize,
        px_h: usize,
    },
}

/// нарисовать схему; `None` — рисунок невозможен или не влез в `width` клеток.
/// `roomy` — просторная раскладка: поля вокруг подписей и зазоры вдвое-втрое
/// шире, чтобы у фигур было место на настоящий контур
pub(crate) fn draw(flow: &Flow, dir: Dir, width: usize, look: Look, roomy: bool) -> Option<Output> {
    if flow.nodes.is_empty() {
        return None;
    }
    let mut l = Layout::new(flow, dir, roomy);
    l.build()?;
    let (w, h) = l.canvas_size();
    if std::env::var_os("MD2ANSI_LAYOUT_DEBUG").is_some() {
        eprintln!(
            "layout: canvas={w}x{h} cells={} width={width} direction={:?}",
            w.saturating_mul(h),
            dir
        );
    }
    if w > width || w.saturating_mul(h) > MAX_CELLS {
        return None;
    }
    // на любой нет-линиевой поверхности ребро между соседними узлами —
    // косая линия от порта к порту
    l.skew = !matches!(look, Look::Lines);
    // сетка клеток: что занято линией, фигурой или рамкой — по ней подписи
    // рёбер ищут свободное место
    let mut cv = Canvas::new(w, h);
    l.draw_edges(&mut cv);
    l.draw_nodes(&mut cv);
    l.draw_clusters(&mut cv);
    // углы линий — скруглённые, пока в клетке нет другой линии или рамки
    for path in &l.paths {
        if path.len() > 2 {
            for p in &path[1..path.len() - 1] {
                let (x, y) = l.screen(p.0, p.1);
                if !l.skew {
                    cv.soften(x, y);
                }
            }
        }
    }
    l.draw_tips(&mut cv);
    let mut out = match look {
        Look::Lines => Output::Rows({
            l.draw_labels(&mut cv);
            cv.rows()
        }),
        Look::Dots(inks) => Output::Rows(l.paint(&cv, inks)),
        Look::Image(inks, cell) => {
            let (rgba, px_w, px_h, dx, dy, rows) = l.paint_image(&cv, inks, cell);
            Output::Image {
                rgba,
                cols: w,
                px_w,
                px_h,
                dx,
                dy,
                rows,
            }
        }
        Look::Placeholders(inks, cell) => match l.paint_placeholders(&cv, inks, cell) {
            Some((cells, rgba, px_w, px_h, ..)) => Output::Placeholders {
                cells,
                cols: w,
                rgba,
                px_w,
                px_h,
            },
            // схема не кодируется клетками — рисуется точками
            None => Output::Rows(l.paint(&cv, inks)),
        },
    };
    // подпись, не уместившаяся целиком, теряла данные: честнее исходник
    if l.label_miss.get() {
        return None;
    }
    trim_trailing(&mut out);
    Some(out)
}

/// пустые строки снизу — запас рисунка под подписи, а не его часть.
/// Картинке строки не стригутся: её низ выровнен по контурам в
/// `paint_image`, и лишний пропуск уронил бы следующий абзац на рисунок
fn trim_trailing(out: &mut Output) {
    if let Output::Rows(rows) = out {
        while rows.last().is_some_and(|r| r.is_empty()) {
            rows.pop();
        }
    }
}

/// элемент слоя: узел или фиктивный узел (проход ребра через слой)
#[derive(Debug)]
struct Item {
    node: Option<usize>,
    rank: usize,
    cluster: Option<usize>,
    /// позиция вдоль поперечной оси
    cross: isize,
    /// ширина поперёк потока
    wide: usize,
}

/// участок ребра между соседними слоями
struct Seg {
    edge: usize,
    a: usize,
    b: usize,
    /// порт на стороне `a` и на стороне `b`
    out: isize,
    into: isize,
    /// на сколько клеток выше цели проходит горизонталь поворота
    track: usize,
}

/// горизонталь поворота в одной паре слоёв: какой отрезок поперёк она занимает
/// и из какого порта вышло ребро
#[derive(Clone, Copy)]
struct Turn {
    pair: usize,
    span: (isize, isize),
    from: (usize, isize),
}

impl Turn {
    /// полоса, где лежит `self`, годится и для `other`: отрезки не
    /// пересекаются — или это рёбра из одного порта в разные стороны, они
    /// сливаются в общий ствол
    fn free(&self, other: &Turn) -> bool {
        self.pair != other.pair
            || self.span.1 < other.span.0
            || self.span.0 > other.span.1
            || (self.from == other.from
                && (self.span.1 == other.span.0 || self.span.0 == other.span.1))
    }
}

struct Layout<'a> {
    flow: &'a Flow,
    dir: Dir,
    /// размеры узлов на экране
    size: Vec<(usize, usize)>,
    text: Vec<Vec<String>>,
    /// подписи рёбер, разбитые на строки
    edge_text: Vec<Vec<String>>,
    rank: Vec<usize>,
    /// ребро идёт назад — цикл
    back: Vec<bool>,
    /// рёбра циклов в порядке разбора; для каждого — сторона (`true` — за
    /// правым краем схемы) и номер полосы на ней
    backs: Vec<usize>,
    back_side: Vec<bool>,
    back_lane: Vec<usize>,
    /// место за крайней полосой под подписи рёбер цикла: [слева, справа]
    back_room: [isize; 2],
    /// рабочие массивы упаковки (`place`): одни на всю раскладку, чтобы не
    /// выделять память на каждом слое и в каждом проходе
    pack_wish: Vec<isize>,
    pack_left: Vec<isize>,
    items: Vec<Item>,
    ranks: Vec<Vec<usize>>,
    /// элементы каждого ребра от источника к цели
    chains: Vec<Vec<usize>>,
    seg_of: Vec<Vec<usize>>,
    segs: Vec<Seg>,
    /// участки, входящие в элемент и выходящие из него
    prev: Vec<Vec<usize>>,
    next: Vec<Vec<usize>>,
    rank_top: Vec<isize>,
    rank_h: Vec<usize>,
    /// сколько клеток над слоем занимает рамка подграфа
    above: Vec<isize>,
    /// блоки подграфов: где стоит и насколько широк (поперёк потока)
    cpos: Vec<isize>,
    cwide: Vec<isize>,
    /// у какой-то подписи рёбра не нашлось места целиком: рисунок неполон,
    /// честнее показать исходник
    label_miss: Cell<bool>,
    /// рамки подграфов: (начало вдоль потока, поперёк, длина, ширина)
    frames: Vec<(isize, isize, usize, usize)>,
    /// маршрут каждого ребра: (вдоль потока, поперёк)
    paths: Vec<Vec<(isize, isize)>>,
    main_len: isize,
    cross_len: isize,
    /// клеток между узлами и слоями; пиксельному рисунку нужно больше места,
    /// чтобы у фигур были настоящие контуры, а не клетки-пятна
    node_gap: isize,
    rank_gap: usize,
    /// полей вокруг подписи узла: столько же строк сверху и снизу
    room: usize,
    /// ребро между соседними узлами рисуется косой линией от порта к порту,
    /// как в mermaid; в линиях остаётся коленом
    skew: bool,
}

impl<'a> Layout<'a> {
    fn new(flow: &'a Flow, dir: Dir, roomy: bool) -> Self {
        let edge_text: Vec<Vec<String>> = flow
            .edges
            .iter()
            .map(|e| wrap(e.label.as_deref().unwrap_or(""), EDGE_WRAP))
            .collect();
        let room = if roomy { 1 } else { 0 };
        let mut size = Vec::with_capacity(flow.nodes.len());
        let mut text = Vec::with_capacity(flow.nodes.len());
        // рёбра каждого узла: (сколько выходит, сколько входит). Порты на
        // стороне стоят не ближе двух клеток друг к другу, и узел не уже,
        // чем нужно, чтобы они все поместились
        let mut degree = vec![(0usize, 0usize); flow.nodes.len()];
        // линиям с подписями нужно больше места: соседние расходятся под
        // подпись (`spread`: ширина подписи + 3). [сумма, минимум] по выходам
        // и по входам — сумма без минимума умещается при любом порядке линий
        let mut span = vec![(0isize, isize::MAX, 0isize, isize::MAX); flow.nodes.len()];
        for (ei, e) in flow.edges.iter().enumerate() {
            degree[e.from].0 += 1;
            degree[e.to].1 += 1;
            let need = match &e.label {
                Some(_) => 3 + widest(&edge_text[ei]) as isize,
                None => 2,
            };
            span[e.from].0 += need;
            span[e.from].1 = span[e.from].1.min(need);
            span[e.to].2 += need;
            span[e.to].3 = span[e.to].3.min(need);
        }
        for (u, node) in flow.nodes.iter().enumerate() {
            let mut lines = wrap(&node.label, LABEL_WRAP);
            // точка и полоса — маленькие без подписи: порты сходятся в центр
            let bare = matches!(node.shape, Shape::Dot | Shape::Bar);
            let side_room = if bare {
                1
            } else {
                2 * degree[u].0.max(degree[u].1).saturating_sub(1) + 1
            };
            // клеток в ряду линий: сумма без минимума
            let row = |sum: isize, min: isize| {
                if min == isize::MAX {
                    0
                } else {
                    (sum - min + 1).max(0) as usize
                }
            };
            let room_labels = row(span[u].0, span[u].1).max(row(span[u].2, span[u].3));
            let longest = widest(&lines);
            let mut w = match node.shape {
                Shape::Subroutine | Shape::Hexagon => longest + 6,
                Shape::Dot | Shape::Bar => 3,
                _ => longest + 4,
            }
            .max(if bare { 3 } else { 5 });
            // одна короткая строка в круге — три строки (видит и `draw_shape`),
            // иначе круг — как скруглённый прямоугольник
            let round = node.shape == Shape::Circle && lines.len() == 1 && longest <= 5;
            let extra = if node.shape == Shape::Cylinder { 4 } else { 2 };
            if dir.vertical() {
                w = w.max(side_room.max(room_labels) + 2 * side_pad(node.shape, true));
            } else if !glyph_side(node.shape, (w, lines.len() + extra)) {
                // порта сбоку, на стороне-линии: пустые строки выше и ниже
                // текста, по очереди. Сбоку знак — скобка, носик: фигуру не
                // вытягиваем, её рёбра сливаются в ствол и входят в один порт
                let mut top = true;
                while lines.len() < side_room {
                    if top {
                        lines.insert(0, String::new());
                    } else {
                        lines.push(String::new());
                    }
                    top = !top;
                }
            }
            // поля вокруг подписи: фигуре место на настоящий контур
            let w = (w + 2 * room) | 1;
            let h = match node.shape {
                Shape::Dot | Shape::Bar => 3 + 2 * room,
                Shape::Cylinder | Shape::Decision => lines.len() + 4 + 2 * room,
                _ if round => 3 + 2 * room,
                _ => lines.len() + 2 + 2 * room,
            };
            size.push((w, h));
            text.push(lines);
        }
        Layout {
            flow,
            dir,
            node_gap: if roomy { 3 * NODE_GAP } else { NODE_GAP },
            rank_gap: if roomy { 2 * RANK_GAP } else { RANK_GAP },
            room,
            skew: false,
            size,
            edge_text,
            text,
            rank: Vec::new(),
            back: Vec::new(),
            backs: Vec::new(),
            back_side: Vec::new(),
            back_lane: Vec::new(),
            back_room: [0; 2],
            pack_wish: Vec::new(),
            pack_left: Vec::new(),
            items: Vec::new(),
            ranks: Vec::new(),
            chains: Vec::new(),
            seg_of: Vec::new(),
            segs: Vec::new(),
            prev: Vec::new(),
            next: Vec::new(),
            rank_top: Vec::new(),
            rank_h: Vec::new(),
            above: Vec::new(),
            cpos: Vec::new(),
            cwide: Vec::new(),
            label_miss: Cell::new(false),
            frames: Vec::new(),
            paths: Vec::new(),
            main_len: 0,
            cross_len: 0,
        }
    }

    /// размер узла вдоль потока и поперёк
    fn main_size(&self, u: usize) -> isize {
        let (w, h) = self.size[u];
        if self.dir.vertical() {
            h as isize
        } else {
            w as isize
        }
    }

    fn cross_size(&self, u: usize) -> usize {
        let (w, h) = self.size[u];
        if self.dir.vertical() {
            w
        } else {
            h
        }
    }

    /// точка и угол прямоугольника — на экране; BT и RL отражают ось потока
    fn screen(&self, main: isize, cross: isize) -> (isize, isize) {
        match self.dir {
            Dir::Tb => (cross, main),
            Dir::Bt => (cross, self.main_len - 1 - main),
            Dir::Lr => (main, cross),
            Dir::Rl => (self.main_len - 1 - main, cross),
        }
    }

    fn corner(&self, main: isize, cross: isize, w: usize, h: usize) -> (isize, isize) {
        match self.dir {
            Dir::Tb => (cross, main),
            Dir::Bt => (cross, self.main_len - h as isize - main),
            Dir::Lr => (main, cross),
            Dir::Rl => (self.main_len - w as isize - main, cross),
        }
    }

    /* ===== слои ===== */

    /// разложить целиком: слои, порядок, координаты, порты, маршруты.
    /// `None` — рисунок невозможен: порядок подграфов противоречив или ребру
    /// цикла не осталось свободной полосы
    fn build(&mut self) -> Option<()> {
        self.rank_nodes()?;
        self.build_items();
        self.order();
        if !self.coordinate() || !self.back_lanes() {
            return None;
        }
        self.ports();
        if self.straighten() {
            self.ports();
        }
        let tracks = self.tracks();
        self.geometry(&tracks);
        self.route();
        self.label_room();
        Some(())
    }

    /// обход в глубину находит рёбра циклов; слой узла — самый длинный путь
    /// от источников (порядок готовности обхода — топологический)
    fn rank_nodes(&mut self) -> Option<()> {
        let n = self.flow.nodes.len();
        let mut out: Vec<Vec<(usize, usize)>> = vec![Vec::new(); n];
        for (ei, e) in self.flow.edges.iter().enumerate() {
            out[e.from].push((ei, e.to));
        }
        // 1 — не бывал, 2 — на стеке, 3 — готов
        let mut state = vec![1u8; n];
        let mut back = vec![false; self.flow.edges.len()];
        let mut done = Vec::with_capacity(n);
        for start in 0..n {
            if state[start] != 1 {
                continue;
            }
            state[start] = 2;
            let mut stack = vec![(start, 0usize)];
            while let Some(&mut (u, ref mut k)) = stack.last_mut() {
                if *k < out[u].len() {
                    let (ei, v) = out[u][*k];
                    *k += 1;
                    match state[v] {
                        1 => {
                            state[v] = 2;
                            stack.push((v, 0));
                        }
                        2 => back[ei] = true,
                        _ => {}
                    }
                } else {
                    state[u] = 3;
                    done.push(u);
                    stack.pop();
                }
            }
        }
        let mut rank = vec![0usize; n];
        for &u in done.iter().rev() {
            for &(ei, v) in &out[u] {
                if !back[ei] {
                    rank[v] = rank[v].max(rank[u] + 1);
                }
            }
        }
        self.rank = rank;
        self.back = back;
        Some(())
    }

    fn build_items(&mut self) {
        let n = self.flow.nodes.len();
        self.items = (0..n)
            .map(|u| Item {
                node: Some(u),
                rank: self.rank[u],
                cluster: self.flow.nodes[u].cluster,
                cross: 0,
                wide: self.cross_size(u),
            })
            .collect();
        self.chains = vec![Vec::new(); self.flow.edges.len()];
        self.seg_of = vec![Vec::new(); self.flow.edges.len()];
        for (ei, e) in self.flow.edges.iter().enumerate() {
            if self.back[ei] {
                continue;
            }
            // фиктивный узел лежит в подграфе, только если ребро не выходит из него
            let (ca, cb) = (
                self.flow.nodes[e.from].cluster,
                self.flow.nodes[e.to].cluster,
            );
            let cluster = if ca.is_some() && ca == cb { ca } else { None };
            let mut chain = vec![e.from];
            for r in self.rank[e.from] + 1..self.rank[e.to] {
                chain.push(self.items.len());
                self.items.push(Item {
                    node: None,
                    rank: r,
                    cluster,
                    cross: 0,
                    wide: 1,
                });
            }
            chain.push(e.to);
            self.chains[ei] = chain;
        }
        self.prev = vec![Vec::new(); self.items.len()];
        self.next = vec![Vec::new(); self.items.len()];
        for (ei, chain) in self.chains.iter().enumerate() {
            for seg in chain.windows(2) {
                self.next[seg[0]].push(self.segs.len());
                self.prev[seg[1]].push(self.segs.len());
                self.seg_of[ei].push(self.segs.len());
                self.segs.push(Seg {
                    edge: ei,
                    a: seg[0],
                    b: seg[1],
                    out: 0,
                    into: 0,
                    track: 0,
                });
            }
        }
    }

    /* ===== порядок ===== */

    fn order(&mut self) {
        let n = self.flow.nodes.len();
        // исходный порядок — обход в глубину от узлов в порядке объявления
        let mut fwd: Vec<Vec<usize>> = vec![Vec::new(); n];
        for (ei, e) in self.flow.edges.iter().enumerate() {
            if !self.back[ei] {
                fwd[e.from].push(ei);
            }
        }
        let depth = self.rank.iter().copied().max().unwrap_or(0) + 1;
        self.ranks = vec![Vec::new(); depth];
        let mut seen = vec![false; n];
        for start in 0..n {
            if seen[start] {
                continue;
            }
            seen[start] = true;
            self.enter(start, &fwd);
            let mut stack = vec![(start, 0usize)];
            while let Some(&mut (u, ref mut k)) = stack.last_mut() {
                if *k < fwd[u].len() {
                    let v = self.flow.edges[fwd[u][*k]].to;
                    *k += 1;
                    if !seen[v] {
                        seen[v] = true;
                        self.enter(v, &fwd);
                        stack.push((v, 0));
                    }
                } else {
                    stack.pop();
                }
            }
        }
        self.barycenter(6);
        if !self.flow.clusters.is_empty() {
            self.order_clusters();
        }
        // концы рёбер циклов — к правому краю слоя: полоса не заденет соседей.
        // Фиктивные узлы остаются на месте: звено длинного ребра не должно
        // скакать с боку на бок от слоя к слою
        if self.flow.clusters.is_empty() {
            let mut touch = vec![false; n];
            for (ei, e) in self.flow.edges.iter().enumerate() {
                if self.back[ei] {
                    touch[e.from] = true;
                    touch[e.to] = true;
                }
            }
            for r in &mut self.ranks {
                let (inner, outer): (Vec<usize>, Vec<usize>) =
                    r.iter()
                        .copied()
                        .partition(|&it| match self.items[it].node {
                            Some(u) => touch[u],
                            None => false,
                        });
                *r = outer;
                r.extend(inner);
            }
        }
    }

    /// узел входит в свой слой вместе с фиктивными узлами всех своих рёбер —
    /// иначе звенья ребра в уже посещённую цель остались бы вне слоя
    fn enter(&mut self, u: usize, fwd: &[Vec<usize>]) {
        self.ranks[self.rank[u]].push(u);
        for &ei in &fwd[u] {
            let chain = &self.chains[ei];
            for &d in &chain[1..chain.len() - 1] {
                self.ranks[self.items[d].rank].push(d);
            }
        }
    }

    /// порядок в слое — по середине положений соседей; элементы подграфа
    /// получают общий ключ и остаются подряд
    fn barycenter(&mut self, rounds: usize) {
        let depth = self.ranks.len();
        for round in 0..rounds {
            let down = round % 2 == 0;
            for k in self.pass(depth, down) {
                let near = self.marks(&self.ranks[if down { k - 1 } else { k + 1 }]);
                let level = self.ranks[k].clone();
                let mut keyed: Vec<(f32, f32, usize, usize)> = level
                    .iter()
                    .enumerate()
                    .map(|(j, &it)| {
                        // без соседей узел держится своего места — по координате,
                        // не по индексу: индексы и клетки не сравнивать
                        let bary = self
                            .bary(it, &near, down)
                            .unwrap_or_else(|| self.center(it) as f32);
                        (bary, bary, j, it)
                    })
                    .collect();
                // сплочённость: ключ подграфа — середина его элементов
                for c in 0..self.flow.clusters.len() {
                    let members: Vec<usize> = (0..keyed.len())
                        .filter(|&j| self.items[keyed[j].3].cluster == Some(c))
                        .collect();
                    if members.len() > 1 {
                        let mean =
                            members.iter().map(|&j| keyed[j].0).sum::<f32>() / members.len() as f32;
                        for j in members {
                            keyed[j].0 = mean;
                        }
                    }
                }
                keyed.sort_by(|a, b| {
                    a.0.total_cmp(&b.0)
                        .then(a.1.total_cmp(&b.1))
                        .then(a.2.cmp(&b.2))
                });
                self.ranks[k] = keyed.into_iter().map(|k| k.3).collect();
            }
        }
    }

    /// подграфы во всех слоях идут в одном порядке — иначе рамки не сложатся.
    /// Порядок — по большинству: в каждом слое, где есть оба, считают, кто левее.
    /// Узлы вне подграфов держатся места за подграфом слева от себя
    fn order_clusters(&mut self) {
        let nc = self.flow.clusters.len();
        let mut before = vec![vec![0usize; nc]; nc];
        for level in &self.ranks {
            for (i, &a) in level.iter().enumerate() {
                for &b in &level[i + 1..] {
                    if let (Some(x), Some(y)) = (self.items[a].cluster, self.items[b].cluster) {
                        before[x][y] += 1;
                    }
                }
            }
        }
        // сортировка вставками: x раньше y, если чаще бывал левее
        let mut order: Vec<usize> = (0..nc).collect();
        for i in 1..nc {
            let (mut j, x) = (i, order[i]);
            while j > 0 && before[order[j - 1]][x] < before[x][order[j - 1]] {
                order[j] = order[j - 1];
                j -= 1;
            }
            order[j] = x;
        }
        let place: Vec<usize> = {
            let mut place = vec![0usize; nc];
            for (k, &c) in order.iter().enumerate() {
                place[c] = k;
            }
            place
        };
        for level in &mut self.ranks {
            let mut key = Vec::with_capacity(level.len());
            let mut cur = -0.5f32;
            for &it in level.iter() {
                match self.items[it].cluster {
                    Some(c) => {
                        cur = place[c] as f32;
                        key.push(cur);
                    }
                    None => key.push(cur + 0.25),
                }
            }
            let mut idx: Vec<usize> = (0..level.len()).collect();
            idx.sort_by(|&a, &b| key[a].total_cmp(&key[b]).then(a.cmp(&b)));
            *level = idx.iter().map(|&i| level[i]).collect();
        }
    }

    /// слои обхода: сверху вниз — все, кроме первого; снизу вверх — наоборот
    fn pass(&self, depth: usize, down: bool) -> Vec<usize> {
        if down {
            (1..depth).collect()
        } else {
            (0..depth.saturating_sub(1)).rev().collect()
        }
    }

    /// отметки элементов одного слоя
    fn marks(&self, level: &[usize]) -> Vec<bool> {
        let mut m = vec![false; self.items.len()];
        for &it in level {
            m[it] = true;
        }
        m
    }

    /// середина клеток соседей из отмеченного слоя; соседей нет — `None`.
    /// Именно середина, а не медиана: развилка встаёт по центру между ветвями
    fn bary(&self, it: usize, near: &[bool], down: bool) -> Option<f32> {
        let mut sum = 0.0;
        let mut n = 0usize;
        for &s in if down { &self.prev[it] } else { &self.next[it] } {
            let m = if down { self.segs[s].a } else { self.segs[s].b };
            if near[m] {
                sum += self.center(m) as f32;
                n += 1;
            }
        }
        (n > 0).then(|| sum / n as f32)
    }

    /// середина элемента в клетках поперёк потока
    fn center(&self, it: usize) -> isize {
        self.items[it].cross + (self.items[it].wide as isize - 1) / 2
    }

    /* ===== координаты ===== */

    fn coordinate(&mut self) -> bool {
        if self.flow.clusters.is_empty() {
            let levels = self.ranks.clone();
            self.align(&levels, 4);
        } else if !self.align_clusters() {
            return false;
        }
        let min = self
            .items
            .iter()
            .filter(|i| i.cluster.is_none())
            .map(|i| i.cross)
            .chain(self.cpos.iter().copied())
            .min()
            .unwrap_or(0);
        for it in &mut self.items {
            it.cross -= min;
        }
        for x in &mut self.cpos {
            *x -= min;
        }
        true
    }

    /// крайние клетки схемы поперёк потока: узлы, фиктивные узлы и рамки
    /// подграфов
    fn cross_extent(&self) -> (isize, isize) {
        let lo = self
            .items
            .iter()
            .map(|i| i.cross)
            .chain(self.cpos.iter().copied())
            .min()
            .unwrap_or(0);
        let hi = self
            .items
            .iter()
            .map(|i| i.cross + i.wide as isize)
            .chain(self.cpos.iter().zip(&self.cwide).map(|(p, w)| p + w))
            .max()
            .unwrap_or(0);
        (lo, hi)
    }

    /// рёбра циклов: каждому — сторона и полоса. Полоса идёт за правым краем
    /// схемы; мешает чужой узел — за левым. Ни там, ни там не пройти — `false`.
    /// Под левые полосы и подписи при них вся схема сдвигается вправо: в
    /// рисунке нет отрицательных клеток
    fn back_lanes(&mut self) -> bool {
        let n = self.flow.edges.len();
        self.backs = (0..n).filter(|&ei| self.back[ei]).collect();
        self.backs.sort_by_key(|&ei| {
            (
                self.rank[self.flow.edges[ei].to],
                Reverse(self.rank[self.flow.edges[ei].from]),
            )
        });
        self.back_side = vec![true; n];
        self.back_lane = vec![0; n];
        // занятые полосы каждой стороны — какие пары слоёв: [слева, справа]
        let mut lanes: [Vec<Vec<(usize, usize)>>; 2] = [Vec::new(), Vec::new()];
        // свободно ли от узла `x` до края схемы в сторону `pos` (вправо — `true`)
        let free = |l: &Self, x: usize, pos: bool| {
            let it = &l.items[x];
            l.ranks[it.rank].iter().all(|&other| {
                let o = &l.items[other];
                o.node.is_none()
                    || if pos {
                        o.cross < it.cross + it.wide as isize
                    } else {
                        o.cross + o.wide as isize > it.cross
                    }
            })
        };
        for &ei in &self.backs {
            let (u, v) = {
                let e = &self.flow.edges[ei];
                (e.from, e.to)
            };
            let side = if free(self, u, true) && free(self, v, true) {
                1
            } else if free(self, u, false) && free(self, v, false) {
                0
            } else {
                eprintln!(
                    "back_lanes: ребро {} ({}->{}) не имеет свободного фланга",
                    ei, u, v
                );
                return false;
            };
            let span = (self.rank[v], self.rank[u]);
            let lane = lanes[side]
                .iter()
                .position(|l| l.iter().all(|&(a, b)| b < span.0 || a > span.1))
                .unwrap_or(lanes[side].len());
            if lane == lanes[side].len() {
                lanes[side].push(Vec::new());
            }
            lanes[side][lane].push(span);
            self.back_side[ei] = side == 1;
            self.back_lane[ei] = lane;
        }
        // подпись ребра цикла — за полосой, снаружи схемы: между узлами и
        // полосой ей тесно рядом с подписями прямых рёбер
        for side in 0..2 {
            self.back_room[side] = self
                .backs
                .iter()
                .filter(|&&ei| self.back_side[ei] == (side == 1))
                .filter(|ei| self.flow.edges[**ei].label.is_some())
                .map(|&ei| {
                    let lines = &self.edge_text[ei];
                    if self.dir.vertical() {
                        widest(lines) + 2
                    } else {
                        lines.len()
                    }
                })
                .max()
                .unwrap_or(0) as isize;
        }
        let count = lanes[0].len() as isize;
        if count > 0 {
            // полосы — через две клетки от края, самая дальняя — с местом под подпись
            let shift = (2 + 2 * (count - 1) + self.back_room[0] - self.cross_extent().0).max(0);
            for it in &mut self.items {
                it.cross += shift;
            }
            for x in &mut self.cpos {
                *x += shift;
            }
        }
        true
    }

    /// где ребро цикла подходит к узлу: середина вдоль потока, а поперёк —
    /// правая сторона (`pos`) или левая
    fn back_port(&self, u: usize, pos: bool) -> (isize, isize) {
        let it = &self.items[u];
        (
            self.rank_top[it.rank] + (self.main_size(u) - 1) / 2,
            if pos {
                it.cross + it.wide as isize - 1
            } else {
                it.cross
            },
        )
    }

    /// узел старается встать серединой напротив середины соседей; наложения
    /// разбираются упаковкой слева направо, проходы вниз и вверх чередуются
    fn align(&mut self, levels: &[Vec<usize>], rounds: usize) {
        for lv in levels {
            self.place(lv, None);
        }
        for round in 0..rounds {
            let down = round % 2 == 0;
            for k in self.pass(levels.len(), down) {
                let near = self.marks(&levels[if down { k - 1 } else { k + 1 }]);
                let want: Vec<Option<f32>> = levels[k]
                    .iter()
                    .map(|&it| self.bary(it, &near, down))
                    .collect();
                self.place(&levels[k], Some(&want));
            }
        }
    }

    /// слои, где есть элементы подграфа, — только они
    fn cluster_levels(&self, c: usize) -> Vec<Vec<usize>> {
        self.ranks
            .iter()
            .map(|r| {
                r.iter()
                    .copied()
                    .filter(|&it| self.items[it].cluster == Some(c))
                    .collect()
            })
            .filter(|v: &Vec<usize>| !v.is_empty())
            .collect()
    }

    /// уложить элементы по порядку: каждый как можно ближе к желаемому центру
    /// (или к прежнему месту), но не поверх соседей. Упаковка идёт дважды —
    /// слева направо и справа налево, — и берётся середина: элементы,
    /// спорящие за одно место, встают вокруг него, а не кучкой справа.
    /// Узел слияния — по центру между своими источниками
    fn place(&mut self, items: &[usize], want: Option<&[Option<f32>]>) {
        let n = items.len();
        // рабочие массивы — свои, переиспользуемые: вынимаются на время работы
        let mut wish = std::mem::take(&mut self.pack_wish);
        let mut left = std::mem::take(&mut self.pack_left);
        wish.clear();
        // середина — целая клетка: дробное округление сползает по полклетки за проход
        wish.extend((0..n).map(|j| match want.and_then(|v| v[j]) {
            Some(c) => c.round() as isize - (self.items[items[j]].wide as isize - 1) / 2,
            None => self.items[items[j]].cross,
        }));
        // на сколько сдвигается начало элемента `j` относительно начала `j - 1`
        let step = |l: &Self, j: usize| {
            let (a, b) = (
                l.items[items[j - 1]].node.is_none(),
                l.items[items[j]].node.is_none(),
            );
            l.items[items[j - 1]].wide as isize + if a || b { DUMMY_GAP } else { l.node_gap }
        };
        left.clear();
        left.extend_from_slice(&wish);
        for j in 1..n {
            left[j] = left[j].max(left[j - 1] + step(self, j));
        }
        if want.is_none() {
            for (j, &it) in items.iter().enumerate() {
                self.items[it].cross = left[j];
            }
        } else {
            // справа налево — упаковка от правого соседа; середина берётся сразу
            let mut right = wish[n - 1];
            for j in (0..n).rev() {
                if j + 1 < n {
                    right = wish[j].min(right - step(self, j + 1));
                }
                self.items[items[j]].cross = (left[j] + right).div_euclid(2);
            }
        }
        self.pack_wish = wish;
        self.pack_left = left;
    }

    /// подграфы: внутри — та же раскладка, снаружи блок подграфа едет как
    /// целое и во всех слоях стоит одинаково — рамка получается прямоугольником.
    /// Порядок блоков в слоях противоречит сам себе — `false`
    fn align_clusters(&mut self) -> bool {
        let nc = self.flow.clusters.len();
        let mut inner = vec![0isize; self.items.len()];
        let mut cwide = vec![0isize; nc];
        for (c, width) in cwide.iter_mut().enumerate() {
            let levels = self.cluster_levels(c);
            if levels.is_empty() {
                continue;
            }
            self.align(&levels, 4);
            let min = levels
                .iter()
                .flatten()
                .map(|&it| self.items[it].cross)
                .min()
                .unwrap_or(0);
            let mut right = 0;
            // поле рамки поперёк: клетка, а у горизонтального потока две —
            // над элементами строка заголовка
            let pad = if self.dir.vertical() { 1 } else { 2 };
            for &it in levels.iter().flatten() {
                let x = self.items[it].cross - min + pad;
                self.items[it].cross = x;
                inner[it] = x;
                right = right.max(x + self.items[it].wide as isize);
            }
            // в вертикальном потоке заголовок лежит на верхней стороне рамки,
            // и рамка не уже него; в горизонтальном он идёт строкой внутри, и
            // ему нужна длина рамки — о ней заботится `geometry`
            *width = if self.dir.vertical() {
                (right + 1).max(
                    self.flow.clusters[c]
                        .title
                        .as_deref()
                        .map(title_width)
                        .unwrap_or(0) as isize
                        + 6,
                )
            } else {
                right + 1
            };
        }
        // внешний уровень: блок подграфа сдвигается вправо целиком, если в
        // каком-то слое ему не хватило места; соседи справо уходят за ним
        let mut cpos = vec![0isize; nc];
        let ranks = self.ranks.clone();
        // слои, на которых у подграфа есть свои элементы: интервал активного
        // подграфа резервируется и на промежуточных слоях БЕЗ его элементов —
        // посторонний узел там раньше втискивался в рамку и сливался со
        // стенкой (A и C в подграфе, B между ними — снаружи)
        let mut span = vec![(usize::MAX, 0usize); nc];
        for (r, level) in self.ranks.iter().enumerate() {
            for &it in level {
                if let Some(c) = self.items[it].cluster {
                    span[c].0 = span[c].0.min(r);
                    span[c].1 = span[c].1.max(r);
                }
            }
        }
        let mut settled = false;
        // потолок итераций: смещения монотонны (клетки только отодвигаются
        // вправо, позиции рамок только растут), так что цикл сходится или
        // упирается в противоречие. 32 прохода не хватало большим схемам с
        // дюжиной рамок — им требовались сотни проходов
        let settle_cap = 512;
        for _ in 0..settle_cap {
            let mut moved = false;
            for level in &ranks {
                let mut prev_end: Option<isize> = None;
                let mut block: Option<usize> = None;
                for &it in level {
                    let (dummy, cluster, own, mut x) = {
                        let item = &self.items[it];
                        (
                            item.node.is_none(),
                            item.cluster,
                            item.wide as isize,
                            item.cross,
                        )
                    };
                    match cluster {
                        Some(c) => {
                            // блок входит в расчёт один раз — на входе
                            if block != Some(c) {
                                let need = prev_end.map_or(cpos[c], |end| end.max(cpos[c]));
                                if need > cpos[c] {
                                    cpos[c] = need;
                                    moved = true;
                                }
                                block = Some(c);
                            }
                            x = cpos[c];
                        }
                        None => {
                            if let Some(end) = prev_end {
                                x = x.max(end);
                            }
                            self.items[it].cross = x;
                            block = None;
                        }
                    }
                    let gap = if dummy { DUMMY_GAP } else { self.node_gap };
                    let width = match cluster {
                        Some(c) => cwide[c],
                        None => own,
                    };
                    prev_end = Some(x + width + gap);
                }
            }
            // резерв интервала на промежуточных слоях: пересёкся с рамкой
            // активного подграфа — посторонний элемент уходит за его правую
            // стенку, и раскладка сходится заново
            for (r, level) in ranks.iter().enumerate() {
                for c in 0..nc {
                    let (lo, hi) = span[c];
                    if lo == usize::MAX || r < lo || r > hi {
                        continue;
                    }
                    if level.iter().any(|&it| self.items[it].cluster == Some(c)) {
                        continue; // на этом слое блок и так в расчёте
                    }
                    let end = cpos[c] + cwide[c];
                    for &it in level {
                        if self.items[it].cluster.is_some() {
                            continue;
                        }
                        let x = self.items[it].cross;
                        if x + self.items[it].wide as isize > cpos[c] && x < end {
                            self.items[it].cross = end + DUMMY_GAP;
                            moved = true;
                        }
                    }
                }
            }
            if !moved {
                settled = true;
                break;
            }
        }
        if !settled {
            return false;
        }
        for (item, offset) in self.items.iter_mut().zip(inner) {
            if let Some(c) = item.cluster {
                item.cross = cpos[c] + offset;
            }
        }
        self.cpos = cpos;
        self.cwide = cwide;
        true
    }

    /* ===== геометрия ===== */

    /// порты: где рёбра подходят к узлу, в два прохода. Сначала исходящие —
    /// напротив середины узла, в который они придут; затем входящие — напротив
    /// порта, из которого они выходят. Сосед попадает в сторону узла — ребро
    /// прямое, не попадает — порт в середине узла
    fn ports(&mut self) {
        let (n, ns) = (self.flow.nodes.len(), self.segs.len());
        let (mut out, mut into) = (vec![0isize; ns], vec![0isize; ns]);
        let side = |l: &Self, u: usize| {
            let c = l.items[u].cross;
            let pad = port_pad(l, u);
            (
                c + pad,
                (c + l.items[u].wide as isize - 1 - pad).max(c + pad),
            )
        };
        for u in 0..n {
            let (lo, hi) = side(self, u);
            let mid = self.center(u);
            let mut outs = self.next[u].clone();
            outs.sort_by_key(|&s| self.center(self.segs[s].b));
            let want: Vec<isize> = outs.iter().map(|&s| self.center(self.segs[s].b)).collect();
            // подпись ребра лежит сбоку от линии: соседние линии расходятся под неё
            let need: Vec<isize> = outs
                .iter()
                .map(|&s| 3 + widest(&self.edge_text[self.segs[s].edge]) as isize)
                .collect();
            for (s, x) in outs.into_iter().zip(spread(&want, &need, lo, hi, mid)) {
                out[s] = x;
            }
        }
        // фиктивный узел — вся линия, порт там, где он стоит
        for (s, seg) in self.segs.iter().enumerate() {
            if self.items[seg.a].node.is_none() {
                out[s] = self.items[seg.a].cross;
            }
            if self.items[seg.b].node.is_none() {
                into[s] = self.items[seg.b].cross;
            }
        }
        for u in 0..n {
            let (lo, hi) = side(self, u);
            let mid = self.center(u);
            let mut ins = self.prev[u].clone();
            ins.sort_by_key(|&s| out[s]);
            let want: Vec<isize> = ins.iter().map(|&s| out[s]).collect();
            let ports = spread(&want, &vec![2; ins.len()], lo, hi, mid);
            for (s, x) in ins.into_iter().zip(ports) {
                into[s] = x;
            }
        }
        for (seg, (o, i)) in self.segs.iter_mut().zip(out.into_iter().zip(into)) {
            (seg.out, seg.into) = (o, i);
        }
    }

    /// между какими клетками поперёк потока может встать звено `k` цепи, не
    /// наехав на соседей по слою: (от, до)
    fn room(&self, chain: &[usize], k: usize) -> (isize, isize) {
        let it = chain[k];
        let level = &self.ranks[self.items[it].rank];
        let j = level
            .iter()
            .position(|&x| x == it)
            .expect("звено в своём слое");
        let lo = match j.checked_sub(1) {
            Some(j) => {
                let p = level[j];
                self.items[p].cross + self.items[p].wide as isize + DUMMY_GAP
            }
            None => isize::MIN,
        };
        let hi = match level.get(j + 1) {
            Some(&q) => self.items[q].cross - 1 - DUMMY_GAP,
            None => isize::MAX,
        };
        (lo, hi)
    }

    /// звенья ребра, проходящего через несколько слоёв, — на прямых: фиктивные
    /// узлы съезжают на общую линию, пока между соседями свободно, иначе ребро
    /// виляет на клетку от слоя к слою. Линия — та, на которой помещаются все
    /// звенья: сначала порт цели, за нею порт источника. Цепь не помещается
    /// целиком — от цели к источнику она режется на прямые куски, каждый на
    /// общей прямой своих звеньев, ближайшей к линии предыдущего.
    /// Возвращает, сдвинулись ли звенья: тогда порты пересчитываются, и концы
    /// ребра встают напротив прямой
    fn straighten(&mut self) -> bool {
        let mut moved = false;
        for ei in 0..self.flow.edges.len() {
            let len = self.chains[ei].len();
            if len <= 2 {
                continue;
            }
            let chain = &self.chains[ei];
            let (first, last) = (self.seg_of[ei][0], self.seg_of[ei][len - 2]);
            let (out, into) = (self.segs[first].out, self.segs[last].into);
            let whole = |l: &Self, line: isize| {
                (1..len - 1).all(|k| {
                    let (lo, hi) = l.room(chain, k);
                    (lo..=hi).contains(&line)
                })
            };
            if let Some(line) = [into, out].into_iter().find(|&c| whole(self, c)) {
                for &d in &chain[1..len - 1] {
                    if self.items[d].cross != line {
                        self.items[d].cross = line;
                        moved = true;
                    }
                }
                continue;
            }
            // `start..=end` — звенья очередного куска; линия куска — ближе
            // всего к `want`, линии предыдущего (первый тянется к порту цели)
            let (mut end, mut want) = (len - 2, into);
            while end >= 1 {
                let (mut lo, mut hi) = self.room(chain, end);
                let mut start = end;
                while start > 1 {
                    let (a, b) = self.room(chain, start - 1);
                    if a > hi || lo > b {
                        break;
                    }
                    lo = lo.max(a);
                    hi = hi.min(b);
                    start -= 1;
                }
                // звену и так тесно — стоит, где стояло
                let line = if lo <= hi {
                    want.clamp(lo, hi)
                } else {
                    self.items[chain[end]].cross
                };
                for &d in &chain[start..=end] {
                    if self.items[d].cross != line {
                        self.items[d].cross = line;
                        moved = true;
                    }
                }
                end = start - 1;
                want = line;
            }
        }
        if moved {
            // порты у фиктивных узлов — их новое место
            for seg in &mut self.segs {
                if self.items[seg.a].node.is_none() {
                    seg.out = self.items[seg.a].cross;
                }
                if self.items[seg.b].node.is_none() {
                    seg.into = self.items[seg.b].cross;
                }
            }
        }
        moved
    }

    /// горизонтали поворотов в одной паре слоёв не ложатся друг на друга:
    /// каждая следующая полоса — клеткой дальше от цели. Внутри пары сначала
    /// короткие повороты: им место ближе к цели, длинные огибают их сверху.
    /// Возвращает число полос на пару слоёв
    fn tracks(&mut self) -> Vec<usize> {
        let mut order: Vec<usize> = (0..self.segs.len())
            .filter(|&s| self.segs[s].out != self.segs[s].into)
            .collect();
        order.sort_by_key(|&s| {
            (
                self.items[self.segs[s].b].rank,
                (self.segs[s].out - self.segs[s].into).abs(),
            )
        });
        let depth = self.ranks.len();
        let mut lanes: Vec<Vec<Turn>> = Vec::new();
        let mut count = vec![0usize; depth];
        for s in order {
            let turn = Turn {
                pair: self.items[self.segs[s].b].rank,
                span: (
                    self.segs[s].out.min(self.segs[s].into),
                    self.segs[s].out.max(self.segs[s].into),
                ),
                from: (self.segs[s].a, self.segs[s].out),
            };
            // свободная полоса другого слоя годится: слои обрабатываются по порядку
            let lane = lanes
                .iter()
                .position(|l| l.iter().all(|t| t.free(&turn)))
                .unwrap_or(lanes.len());
            if lane == lanes.len() {
                lanes.push(Vec::new());
            }
            lanes[lane].push(turn);
            self.segs[s].track = lane;
            count[turn.pair] = count[turn.pair].max(lane + 1);
        }
        count
    }

    /// начало каждого слоя вдоль потока: слой за слоем, с зазором под рёбра
    /// между ними и рамками подграфов над первым и под последним
    fn tops(
        &self,
        tracks: &[usize],
        label: &[(usize, usize)],
        aside: &[usize],
        above: &[isize],
        below: &[isize],
    ) -> Vec<isize> {
        let depth = self.ranks.len();
        let mut top = vec![above[0]; depth];
        for k in 1..depth {
            // под поворотом остаётся ряд вертикали: угол ребра не ложится
            // на угол рамки цели
            let (t, (rows, wide)) = (tracks[k], label[k]);
            let gap = if self.dir.vertical() {
                // подпись — строками под источником, над углом поворота
                (t + 2).max(self.rank_gap).max(rows)
            } else {
                // подпись — над первым отрезком, с клеткой от узла и от поворота
                4.max(t + 2).max(wide + 4) + aside[k]
            };
            top[k] =
                top[k - 1] + self.rank_h[k - 1] as isize + gap as isize + below[k - 1] + above[k];
        }
        top
    }

    /// начало каждого слоя вдоль потока и длина всей схемы
    fn geometry(&mut self, tracks: &[usize]) {
        let depth = self.ranks.len();
        self.rank_h = (0..depth)
            .map(|k| {
                self.ranks[k]
                    .iter()
                    .filter_map(|&it| self.items[it].node)
                    .map(|u| self.main_size(u))
                    .max()
                    .unwrap_or(0)
                    .max(0) as usize
            })
            .collect();
        // подписи рёбер, чей первый отрезок идёт в этот слой: сколько рядов
        // и какой ширины место под них. Подпись лежит вдоль отрезка; в
        // вертикальном потоке над её строками должен уместиться угол поворота
        let mut label = vec![(0usize, 0usize); depth];
        for seg in &self.segs {
            if self.items[seg.a].node.is_none() || self.flow.edges[seg.edge].label.is_none() {
                continue;
            }
            let lines = &self.edge_text[seg.edge];
            let turn = if seg.out == seg.into {
                0
            } else {
                2 + seg.track
            };
            let (rows, wide) = &mut label[self.items[seg.b].rank];
            *rows = (*rows).max(lines.len() + turn);
            *wide = (*wide).max(widest(lines));
        }
        // линия не доходит до знака на боку узла — пара слоёв шире на столько же
        let mut aside = vec![0usize; depth];
        for seg in &self.segs {
            let e = &self.flow.edges[seg.edge];
            let pair = self.items[seg.b].rank;
            aside[pair] = (self.aside(seg.a, e.start != End::None)
                + self.aside(seg.b, e.end != End::None)) as usize;
        }
        // рамка подграфа занимает место над первым и под последним своим слоем
        let nc = self.flow.clusters.len();
        let mut above = vec![0isize; depth];
        let mut below = vec![0isize; depth];
        let mut first = vec![usize::MAX; nc];
        let mut last = vec![0usize; nc];
        for (k, level) in self.ranks.iter().enumerate() {
            for &it in level {
                if let Some(c) = self.items[it].cluster {
                    first[c] = first[c].min(k);
                    last[c] = k;
                }
            }
        }
        for c in 0..nc {
            if first[c] != usize::MAX {
                above[first[c]] = FRAME_PAD as isize;
                below[last[c]] = FRAME_PAD as isize;
            }
        }
        // рамка над первым слоем и под последним — внутри рисунка
        self.rank_top = self.tops(tracks, &label, &aside, &above, &below);
        if !self.dir.vertical() {
            // заголовок идёт строкой внутри рамки: короткому подграфу
            // добавляют места под последним слоем
            for c in 0..nc {
                if first[c] == usize::MAX {
                    continue;
                }
                let title = self.flow.clusters[c]
                    .title
                    .as_deref()
                    .map(title_width)
                    .unwrap_or(0);
                let len = self.rank_top[last[c]] + self.rank_h[last[c]] as isize
                    - (self.rank_top[first[c]] - FRAME_PAD as isize);
                let need = title as isize + 4 - len;
                if need > 0 {
                    below[last[c]] += need;
                }
            }
            self.rank_top = self.tops(tracks, &label, &aside, &above, &below);
        }
        self.main_len =
            self.rank_top[depth - 1] + self.rank_h[depth - 1] as isize + below[depth - 1];
        self.above = above;
        // поперёк рамка — блок целиком: он мог стать шире под заголовок
        self.frames = vec![(0, 0, 0, 0); nc];
        for c in 0..nc {
            if first[c] == usize::MAX {
                continue;
            }
            let top = self.rank_top[first[c]] - FRAME_PAD as isize;
            // под последним слоем — поле рамки, а в горизонтальном потоке ещё
            // и место, добавленное под заголовок
            let len = self.rank_top[last[c]] + self.rank_h[last[c]] as isize + below[last[c]] - top;
            self.frames[c] = (top, self.cpos[c], len as usize, self.cwide[c] as usize);
        }
    }

    /* ===== маршруты ===== */

    /// на сколько клеток линия ребра не доходит до стороны элемента. Сбоку у
    /// узла стоит знак — скобка, носик, двойная черта: наконечник не заменяет
    /// его, а останавливается рядом; без наконечника линия заходит под знак,
    /// и знак ложится поверх
    fn aside(&self, it: usize, mark: bool) -> isize {
        match self.items[it].node {
            Some(u)
                if mark
                    && !self.dir.vertical()
                    && glyph_side(self.flow.nodes[u].shape, self.size[u]) =>
            {
                1
            }
            _ => 0,
        }
    }

    /// то же для ребра цикла в вертикальном потоке: оно идёт вдоль экрана и
    /// подходит к узлу сбоку
    fn side_aside(&self, u: usize, mark: bool) -> isize {
        if mark && self.dir.vertical() && glyph_side(self.flow.nodes[u].shape, self.size[u]) {
            1
        } else {
            0
        }
    }

    /// маршрут каждого ребра: (вдоль потока, поперёк)
    fn route(&mut self) {
        let mut paths: Vec<Vec<(isize, isize)>> = vec![Vec::new(); self.flow.edges.len()];
        for (path, segs) in paths.iter_mut().zip(&self.seg_of) {
            for &si in segs {
                let s = &self.segs[si];
                let (ra, rb) = (self.items[s.a].rank, self.items[s.b].rank);
                // от рамки источника до рамки цели; фиктивный узел — сама линия
                let edge = &self.flow.edges[s.edge];
                // точка и полоса рамки не имеют: линия доходит до самого
                // знака в центре, иначе между ними висела пустая строка
                // с обрывком ╷
                let bare =
                    |l: &Self, u: usize| matches!(l.flow.nodes[u].shape, Shape::Dot | Shape::Bar);
                let start = match self.items[s.a].node {
                    Some(u) if bare(self, u) => self.rank_top[ra] + self.main_size(u) / 2,
                    Some(u) => self.rank_top[ra] + self.main_size(u) - 1,
                    None => self.rank_top[ra],
                } + self.aside(s.a, edge.start != End::None);
                let end = match self.items[s.b].node {
                    Some(u) if bare(self, u) => self.rank_top[rb] + self.main_size(u) / 2,
                    _ => self.rank_top[rb],
                } - self.aside(s.b, edge.end != End::None);
                let push = |m: isize, c: isize, path: &mut Vec<(isize, isize)>| {
                    if path.last() != Some(&(m, c)) {
                        path.push((m, c));
                    }
                };
                push(start, s.out, path);
                if s.out != s.into {
                    let turn = end - 2 - s.track as isize - self.above[rb];
                    push(turn, s.out, path);
                    push(turn, s.into, path);
                }
                push(end, s.into, path);
            }
        }
        // рёбра циклов: сторона и полоса выбраны заранее (`back_lanes`);
        // полоса — через две клетки от края схемы, следующая — ещё через две
        let (left, right) = self.cross_extent();
        let mut lane_end = right;
        for &ei in &self.backs {
            let (start, end, u, v) = {
                let e = &self.flow.edges[ei];
                (e.start, e.end, e.from, e.to)
            };
            let pos = self.back_side[ei];
            let (mu, su) = self.back_port(u, pos);
            let (mv, sv) = self.back_port(v, pos);
            let lane_x = if pos {
                right + 2 + 2 * self.back_lane[ei] as isize
            } else {
                left - 2 - 2 * self.back_lane[ei] as isize
            };
            // ребро цикла входит в узел сбоку; в вертикальном потоке это его
            // боковая сторона — у фигуры со знаком на боку наконечник встаёт
            // рядом, а линия без наконечника заходит под знак
            let d = if pos { 1 } else { -1 };
            paths[ei] = vec![
                (mu, su + d * self.side_aside(u, start != End::None)),
                (mu, lane_x),
                (mv, lane_x),
                (mv, sv + d * self.side_aside(v, end != End::None)),
            ];
            if pos {
                lane_end = lane_end.max(lane_x + 1);
            }
        }
        self.paths = paths;
        // правый край: узлы, рамки подграфов и полосы циклов с подписями за ними
        self.cross_len = right.max(
            lane_end
                + if lane_end > right {
                    self.back_room[1]
                } else {
                    0
                },
        );
    }

    /// место под подписи рёбер. В вертикальном потоке подпись стоит сбоку от
    /// первой линии ребра: прямая линия — справа, а линия с поворотом — с той
    /// стороны, куда поворачивает. В горизонтальном — над первым отрезком, а
    /// не поместилась — под ним. Рисунок сдвигается и раздвигается, чтобы
    /// подпись поместилась там целиком: иначе она встанет на соседнюю подпись
    /// или уйдёт за край
    fn label_room(&mut self) {
        let (mut lo, mut hi) = (0, self.cross_len);
        for (ei, path) in self.paths.iter().enumerate() {
            if self.back[ei] || self.flow.edges[ei].label.is_none() || path.len() < 2 {
                continue;
            }
            let lines = &self.edge_text[ei];
            let wide = widest(lines) as isize;
            let x0 = path[0].1;
            let (a, b) = if let Some(p) = self.skew_path(ei) {
                // подпись у середины косой линии, снаружи её наклона
                let (sa, sb) = (p[0], p[1]);
                let rows = lines.len() as isize;
                if self.dir.vertical() {
                    let mid = (sa.0 + sb.0) / 2;
                    if sb.0 < sa.0 {
                        (mid - 1 - wide, mid)
                    } else {
                        (mid + 2, mid + 2 + wide)
                    }
                } else {
                    let mid = (sa.1 + sb.1) / 2;
                    (mid - rows, mid + 1 + rows)
                }
            } else if self.dir.vertical() {
                if path.len() > 2 && path[2].1 < path[1].1 {
                    (x0 - 1 - wide, x0)
                } else {
                    (x0 + 2, x0 + 2 + wide)
                }
            } else {
                (x0 - lines.len() as isize, x0 + lines.len() as isize + 1)
            };
            lo = lo.min(a);
            hi = hi.max(b);
        }
        if lo < 0 {
            for it in &mut self.items {
                it.cross -= lo;
            }
            for x in &mut self.cpos {
                *x -= lo;
            }
            for f in &mut self.frames {
                f.1 -= lo;
            }
            for seg in &mut self.segs {
                seg.out -= lo;
                seg.into -= lo;
            }
            for path in &mut self.paths {
                for p in path {
                    p.1 -= lo;
                }
            }
        }
        self.cross_len = self.cross_len.max(hi) - lo;
    }

    /// размер рисунка на экране
    fn canvas_size(&self) -> (usize, usize) {
        let (m, c) = (
            self.main_len.max(1) as usize,
            self.cross_len.max(1) as usize,
        );
        if self.dir.vertical() {
            (c, m)
        } else {
            (m, c)
        }
    }

    fn points(&self, path: &[(isize, isize)]) -> Vec<(isize, isize)> {
        path.iter().map(|&(m, c)| self.screen(m, c)).collect()
    }

    /* ===== рисунок ===== */

    /// ребро между соседними узлами без фиктивных звеньев: в пиксельном
    /// рисунке — косая линия от порта к порту, плавная, как у mermaid.
    /// Длинные рёбра, петли и линии с поворотами остаются коленами
    fn skew(&self, ei: usize) -> bool {
        if !self.skew || self.chains[ei].len() != 2 {
            return false;
        }
        let s = &self.segs[self.seg_of[ei][0]];
        self.items[s.a].node.is_some() && self.items[s.b].node.is_some()
    }

    /// косой маршрут: прямая от края фигуры источника до края фигуры цели —
    /// без полей под знаки сбоку (`aside`): пикселям они не нужны, контур
    /// рисуется
    fn skew_path(&self, ei: usize) -> Option<Vec<(isize, isize)>> {
        if !self.skew(ei) {
            return None;
        }
        let s = &self.segs[self.seg_of[ei][0]];
        let ua = self.items[s.a].node?;
        self.items[s.b].node?;
        let a = (
            self.rank_top[self.items[s.a].rank] + self.main_size(ua) - 1,
            s.out,
        );
        let b = (self.rank_top[self.items[s.b].rank], s.into);
        Some(vec![self.screen(a.0, a.1), self.screen(b.0, b.1)])
    }

    /// клетки под косой линией: подписи рёбер их обходят
    fn mark_skew(&self, cv: &mut Canvas, p: &[(isize, isize)]) {
        let (a, b) = (p[0], p[p.len() - 1]);
        let steps = (b.0 - a.0).abs().max((b.1 - a.1).abs()).max(1);
        for k in 0..=steps {
            let t = k as f32 / steps as f32;
            let x = (a.0 as f32 + t * (b.0 - a.0) as f32).round() as isize;
            let y = (a.1 as f32 + t * (b.1 - a.1) as f32).round() as isize;
            cv.mark(x, y, N | S | E | W, Stroke::Solid);
        }
    }

    fn draw_edges(&self, cv: &mut Canvas) {
        for (ei, path) in self.paths.iter().enumerate() {
            if path.len() < 2 {
                continue;
            }
            if let Some(p) = self.skew_path(ei) {
                self.mark_skew(cv, &p);
                continue;
            }
            cv.path(&self.points(path), self.flow.edges[ei].stroke);
        }
    }

    fn draw_nodes(&self, cv: &mut Canvas) {
        for u in 0..self.flow.nodes.len() {
            self.draw_node(cv, u);
        }
    }

    /// фигура узла: стороны — линии с плечами (ребро сливается с рамкой),
    /// скобы и скруглённые углы — отдельные знаки поверх. Поля `room` вокруг
    /// подписи: фигура растёт, текст остаётся в середине
    fn draw_node(&self, cv: &mut Canvas, u: usize) {
        let (w, h) = (self.size[u].0 as isize, self.size[u].1 as isize);
        let (x, y) = self.seat(u);
        let (shape, lines, room) = (self.flow.nodes[u].shape, &self.text[u], self.room);
        let (r, b) = (x + w - 1, y + h - 1);
        // строки подписи одна под другой, каждая по центру между left и right
        let (left, right, top) = text_seat(shape, x, y, w, room);
        let text = |cv: &mut Canvas| {
            for (k, l) in lines.iter().enumerate() {
                let pad = ((right - left + 1 - str_width(l) as isize) / 2).max(0);
                cv.text(left + pad, top + k as isize, l, Pen::Text);
            }
        };
        let glyph = |cv: &mut Canvas, gx: isize, gy: isize, ch: char| cv.put(gx, gy, ch, Pen::Line);
        let corners = |cv: &mut Canvas, left: isize, top: isize, right: isize, bottom: isize| {
            for (gx, gy, ch) in [
                (left, top, '╭'),
                (right, top, '╮'),
                (left, bottom, '╰'),
                (right, bottom, '╯'),
            ] {
                cv.put(gx, gy, ch, Pen::Line);
            }
        };
        match shape {
            Shape::Rounded => {
                frame(cv, x, y, r, b);
                corners(cv, x, y, r, b);
                text(cv);
            }
            // верх и низ вжаты на клетку, бока — скобки
            Shape::Stadium => {
                cv.rule(x + 1, r - 1, y, Stroke::Solid);
                cv.rule(x + 1, r - 1, b, Stroke::Solid);
                corners(cv, x + 1, y, r - 1, b);
                for row in y + 1..b {
                    glyph(cv, x, row, '(');
                    glyph(cv, r, row, ')');
                }
                text(cv);
            }
            // двойные бока
            Shape::Subroutine => {
                frame(cv, x, y, r, b);
                for row in y + 1..b {
                    glyph(cv, x + 1, row, '│');
                    glyph(cv, r - 1, row, '│');
                }
                text(cv);
            }
            // два овала: верхний выше текста, нижний ниже
            Shape::Cylinder => {
                cv.rule(x + 1, r - 1, y, Stroke::Solid);
                cv.rule(x + 1, r - 1, b, Stroke::Solid);
                corners(cv, x + 1, y, r - 1, b);
                let mid = y + 2 + 2 * room as isize + lines.len() as isize;
                for (gx, gy, ch) in [
                    (x, y + 1, '╭'),
                    (r, y + 1, '╮'),
                    (x + 1, y + 1, '┘'),
                    (r - 1, y + 1, '└'),
                    (x, mid, '╰'),
                    (r, mid, '╯'),
                    (x + 1, mid, '┐'),
                    (r - 1, mid, '┌'),
                ] {
                    glyph(cv, gx, gy, ch);
                }
                cv.vrule(x, y + 2, mid - 1, Stroke::Solid);
                cv.vrule(r, y + 2, mid - 1, Stroke::Solid);
                text(cv);
            }
            // короткий текст — круглый
            Shape::Circle if lines.len() == 1 && w <= 9 => {
                cv.rule(x + 1, r - 1, y, Stroke::Solid);
                cv.rule(x + 1, r - 1, b, Stroke::Solid);
                corners(cv, x + 1, y, r - 1, b);
                glyph(cv, x, y + 1, '(');
                glyph(cv, r, y + 1, ')');
                text(cv);
            }
            // ромб: скосы в два ряда сверху и снизу, носик — на первой строке
            // текста, остальные строки — с прямыми боками
            Shape::Decision => {
                cv.rule(x + 2, r - 2, y, Stroke::Solid);
                cv.rule(x + 2, r - 2, b, Stroke::Solid);
                for (gx, gy, ch) in [
                    (x + 1, y, '╱'),
                    (r - 1, y, '╲'),
                    (x, y + 1, '╱'),
                    (r, y + 1, '╲'),
                    (x, b - 1, '╲'),
                    (r, b - 1, '╱'),
                    (x + 1, b, '╲'),
                    (r - 1, b, '╱'),
                ] {
                    glyph(cv, gx, gy, ch);
                }
                // бока на строках поля и текста, кроме первой: там носики —
                // знак ложится поверх линии
                cv.vrule(x, y + 2, b - 2, Stroke::Solid);
                cv.vrule(r, y + 2, b - 2, Stroke::Solid);
                glyph(cv, x, top, '<');
                glyph(cv, r, top, '>');
                text(cv);
            }
            // шестиугольник: верх и низ вжаты на клетку
            Shape::Hexagon => {
                cv.rule(x + 1, r - 1, y, Stroke::Solid);
                cv.rule(x + 1, r - 1, b, Stroke::Solid);
                for (gx, gy, ch) in [
                    (x + 1, y, '╱'),
                    (r - 1, y, '╲'),
                    (x + 1, b, '╲'),
                    (r - 1, b, '╱'),
                ] {
                    glyph(cv, gx, gy, ch);
                }
                cv.vrule(x, y + 1, b - 1, Stroke::Solid);
                cv.vrule(r, y + 1, b - 1, Stroke::Solid);
                text(cv);
            }
            // прямоугольник; длинный текст в круге — тоже прямоугольник со скруглением
            Shape::Circle => {
                frame(cv, x, y, r, b);
                corners(cv, x, y, r, b);
                text(cv);
            }
            // точка начала/конца: без рамки, одна точка в центре
            Shape::Dot => glyph(cv, x + w / 2, y + h / 2, '●'),
            // полоса fork/join: толстая линия поперёк потока
            Shape::Bar if self.dir.vertical() => cv.rule(x, r, y + h / 2, Stroke::Thick),
            Shape::Bar => cv.vrule(x + w / 2, y, b, Stroke::Thick),
            _ => {
                frame(cv, x, y, r, b);
                text(cv);
            }
        }
    }

    fn draw_clusters(&self, cv: &mut Canvas) {
        for (c, &(main, cross, len, wide)) in self.frames.iter().enumerate() {
            if wide == 0 {
                continue;
            }
            // (вдоль потока, поперёк) → ширина и высота на экране
            let (w, h) = if self.dir.vertical() {
                (wide, len)
            } else {
                (len, wide)
            };
            let (x, y) = self.corner(main, cross, w, h);
            frame(cv, x, y, x + w as isize - 1, y + h as isize - 1);
            if let Some(title) = &self.flow.clusters[c].title {
                // у вертикального потока заголовок на верхней стороне рамки,
                // у горизонтального — первой строкой внутри: сбоку строки нет
                let room = if self.dir.vertical() { 6 } else { 4 };
                let title = fit_to_width(title, w.saturating_sub(room));
                let row = if self.dir.vertical() { 0 } else { 1 };
                cv.text(x + 2, y + row, &format!(" {title} "), Pen::Title);
            }
        }
    }

    /// наконечники: по направлению последнего (первого) отрезка
    fn draw_tips(&self, cv: &mut Canvas) {
        for (ei, path) in self.paths.iter().enumerate() {
            if path.len() < 2 {
                continue;
            }
            let p = self.points(path);
            let (first, last) = (p[1], p[p.len() - 2]);
            let edge = &self.flow.edges[ei];
            let into = |from: (isize, isize), to: (isize, isize)| (to.0 - from.0, to.1 - from.1);
            tip(cv, p[0], edge.start, into(first, p[0]));
            tip(cv, p[p.len() - 1], edge.end, into(last, p[p.len() - 1]));
        }
    }

    /// подписи рёбер: у вертикальной линии — сбоку, у горизонтальной — над
    /// ней; у ребра цикла — у длинного звена полосы, снаружи схемы
    fn draw_labels(&self, cv: &mut Canvas) {
        let mut taken = Vec::new();
        for (lines, x, y) in self.label_places(cv, &mut taken) {
            self.label(cv, lines, x, y);
        }
        self.draw_cards(cv);
    }

    /// кратности у концов связи (`1`, `0..*`): шаги вдоль линии и поперёк,
    /// обе стороны; текст пробует два выравнивания, чтобы не пересечь
    /// линию или коробку. Места нет — метка пропускается
    fn card_places(&self, cv: &Canvas) -> Vec<(String, isize, isize)> {
        let mut out = Vec::new();
        for ei in 0..self.paths.len() {
            if self.paths[ei].len() < 2 {
                continue;
            }
            let edge = &self.flow.edges[ei];
            if edge.from_card.is_none() && edge.to_card.is_none() {
                continue;
            }
            let p = self.points(&self.paths[ei]);
            if p.len() < 2 {
                continue;
            }
            let into = |a: (isize, isize), b: (isize, isize)| (b.0 - a.0, b.1 - a.1);
            let raw = [
                (p[0], edge.from_card.as_deref(), into(p[1], p[0])),
                (
                    p[p.len() - 1],
                    edge.to_card.as_deref(),
                    into(p[p.len() - 2], p[p.len() - 1]),
                ),
            ];
            for (port, card, d) in raw {
                let Some(card) = card else {
                    continue;
                };
                let w = str_width(card) as isize;
                let along = (d.0.signum(), d.1.signum());
                let side = (along.1, along.0); // поперёк линии
                                               // смещение поперёк шире прежних двух: у коротких связей
                                               // «0..*» иначе не находил места вне фигур
                'found: for o in [1isize, 2, 3, 4] {
                    for s in [1isize, -1, 2, -2] {
                        let a = (
                            port.0 - along.0 * o + side.0 * s,
                            port.1 - along.1 * o + side.1 * s,
                        );
                        if a.0 < 0 || a.1 < 0 {
                            continue;
                        }
                        for x in [a.0, a.0 - w + 1] {
                            if x < 0 || !cv.blank_rect(x, a.1, w as usize, 1) {
                                continue;
                            }
                            out.push((card.to_string(), x, a.1));
                            break 'found;
                        }
                    }
                }
            }
        }
        out
    }

    /// кардинальности на знаковой канве
    fn draw_cards(&self, cv: &mut Canvas) {
        for (card, x, y) in self.card_places(cv) {
            cv.text(x, y, &card, Pen::Label);
        }
    }

    /// где лежат подписи рёбер: (строки, клетка x, клетка y); `cv` — сетка
    /// занятых клеток
    fn label_places(
        &self,
        cv: &Canvas,
        taken: &mut Vec<(isize, isize, usize, usize)>,
    ) -> Vec<(&[String], isize, isize)> {
        let (cw, _) = self.canvas_size();
        let mut places = Vec::new();
        // подпись пробует свои варианты; не уместилась ЦЕЛИКОМ в свободные
        // клетки канвы — рисунок помечается неполным (draw вернёт исходник):
        // обрезанная или перекрытая подпись теряла данные
        let try_place = |taken: &mut Vec<(isize, isize, usize, usize)>,
                         lines: &[String],
                         variants: &[(isize, isize)]|
         -> Option<(isize, isize)> {
            let rows = lines.len() as isize;
            let wide = widest(lines) as isize;
            for &(x, y) in variants {
                let in_bounds = x >= 0 && y >= 0 && x + wide <= cw as isize;
                if !in_bounds {
                    continue;
                }
                let hits = taken.iter().any(|&(tx, ty, tw, th)| {
                    x < tx + tw as isize && tx < x + wide && y < ty + th as isize && ty < y + rows
                });
                if hits {
                    continue;
                }
                if self.label_fits(cv, lines, x, y) {
                    taken.push((x, y, wide as usize, rows as usize));
                    return Some((x, y));
                }
            }
            self.label_miss.set(true);
            if std::env::var_os("MD2ANSI_LAYOUT_DEBUG").is_some() {
                eprintln!("label_miss: {lines:?} варианты {variants:?} не подошли");
            }
            None
        };
        for (ei, path) in self.paths.iter().enumerate() {
            if self.flow.edges[ei].label.is_none() || path.len() < 2 {
                continue;
            }
            let p = self.points(path);
            let lines = &self.edge_text[ei];
            let wide = widest(lines) as isize;
            if self.back[ei] {
                // снаружи полосы: у правой и нижней — справа и снизу,
                // у левой и верхней — слева и сверху
                let out = if self.back_side[ei] { 1 } else { -1 };
                let (a, b) = (p[1], p[2]);
                let mid = (a.1 + b.1) / 2 - (lines.len() as isize - 1) / 2;
                let at = if a.0 == b.0 {
                    (if out > 0 { a.0 + 2 } else { a.0 - 2 - wide }, mid)
                } else {
                    let y = if out > 0 {
                        a.1 + 1
                    } else {
                        a.1 - lines.len() as isize
                    };
                    ((a.0 + b.0) / 2 - wide / 2, y)
                };
                // соседние места — запас: каждое проверяется на пустоту,
                // лишняя попытка ничего не портит
                let mut spots = vec![(at.0, at.1)];
                for dy in [
                    -1isize, 1, -2, 2, -3, 3, -4, 4, -5, 5, -6, 6, -7, 7, -8, 8, -9, 9, -10, 10,
                ] {
                    spots.push((at.0, at.1 + dy));
                }
                for dx in [
                    -1isize, 1, -2, 2, -3, 3, -4, 4, -5, 5, -6, 6, -7, 7, -8, 8, -9, 9, -10, 10,
                ] {
                    spots.push((at.0 + dx, at.1));
                }
                if let Some((x, y)) = try_place(taken, lines, &spots) {
                    places.push((lines.as_slice(), x, y));
                }
                continue;
            }
            // косая линия: подпись у её середины, снаружи наклона — как у mermaid
            if let Some(d) = self.skew_path(ei) {
                let (sa, sb) = (d[0], d[1]);
                let rows = lines.len() as isize;
                let spots = if self.dir.vertical() {
                    let mid = ((sa.0 + sb.0) / 2, (sa.1 + sb.1) / 2);
                    // строки подписи умещаются между фигурами: середина —
                    // желание, но низ подписи не заходит на цель
                    let mid_y = mid.1.max(sa.1 + 1).min(sb.1 - rows);
                    let side = if sb.0 < sa.0 { -1 } else { 1 };
                    let (right, left) = (mid.0 + 2, mid.0 - 1 - wide);
                    let want = if side > 0 { right } else { left };
                    let other = if side > 0 { left } else { right };
                    let mut spots = Vec::new();
                    for dy in [
                        0isize, -1, 1, -2, 2, -3, 3, -4, 4, -5, 5, -6, 6, -7, 7, -8, 8, -9, 9, -10,
                        10,
                    ] {
                        spots.push((want, mid_y + dy));
                        spots.push((other, mid_y + dy));
                    }
                    spots
                } else {
                    let mid = ((sa.0 + sb.0) / 2, (sa.1 + sb.1) / 2);
                    let x = mid.0 - wide / 2;
                    let above = mid.1 - rows;
                    let mut spots = Vec::new();
                    for dx in [
                        0isize, -1, 1, -2, 2, -3, 3, -4, 4, -5, 5, -6, 6, -7, 7, -8, 8, -9, 9, -10,
                        10,
                    ] {
                        spots.push((x + dx, above));
                        spots.push((x + dx, mid.1 + 1));
                    }
                    spots
                };
                if let Some((x, y)) = try_place(taken, lines, &spots) {
                    places.push((lines, x, y));
                }
                continue;
            }
            let (x0, y0) = p[0];
            if self.dir.vertical() {
                let dy = (p[1].1 - y0).signum();
                // линия уходит вбок — подпись с той же стороны: там свободно
                let turn = if p.len() > 2 {
                    (p[2].0 - p[1].0).signum()
                } else {
                    0
                };
                let side = if turn < 0 { -1 } else { 1 };
                let (right, left) = (x0 + 2, x0 - 1 - wide);
                // обе стороны предусмотрены при раскладке (`label_room`):
                // занята своя — подпись уходит на другую
                let x = if side > 0 { right } else { left };
                let other = if side > 0 { left } else { right };
                // строки одна под другой, начиная со следующего ряда; соседи
                // по ряду и по колонке — запасные места (проверяются на пустоту)
                let rows = lines.len() as isize;
                let top = if dy > 0 { y0 + 1 } else { y0 - rows };
                let mut spots = vec![(x, top), (other, top)];
                for dyy in [
                    -1isize, 1, -2, 2, -3, 3, -4, 4, -5, 5, -6, 6, -7, 7, -8, 8, -9, 9, -10, 10,
                ] {
                    spots.push((x, top + dyy));
                    spots.push((other, top + dyy));
                }
                if let Some((x, y)) = try_place(taken, lines, &spots) {
                    places.push((lines, x, y));
                }
            } else {
                // над первым отрезком, по центру свободных клеток. Границы
                // отрезка — по min/max: в RL линия идёт в обратную сторону,
                // «свободными» считались клетки ЗА отрезком, и подпись
                // уезжала на фигуру-источник
                let (lo, hi) = (x0.min(p[1].0), x0.max(p[1].0));
                let free = (hi - lo - 1).max(1);
                let x = lo + 1 + (free - wide.min(free)) / 2;
                let above = y0 - lines.len() as isize;
                let mut spots = vec![(x, above), (x, y0 + 1)];
                for dx in [
                    -1isize, 1, -2, 2, -3, 3, -4, 4, -5, 5, -6, 6, -7, 7, -8, 8, -9, 9, -10, 10,
                ] {
                    spots.push((x + dx, above));
                    spots.push((x + dx, y0 + 1));
                }
                if let Some((x, y)) = try_place(taken, lines, &spots) {
                    places.push((lines, x, y));
                }
            }
        }
        places
    }

    /// вся геометрия схемы на любой поверхности: рамки подграфов, рёбра —
    /// косые участки со скруглениями и колена — наконечники-стрелки, контуры
    /// фигур. Знаки (текст) поверх ставит `signs`
    fn draw_geometry<R: Raster>(&self, r: &mut R) {
        // рамки подграфов: контур через центры краевых клеток
        for &(main, cross, len, wide) in self.frames.iter().filter(|&&(_, _, _, wide)| wide > 0) {
            let (w, h) = if self.dir.vertical() {
                (wide, len)
            } else {
                (len, wide)
            };
            let (x, y) = self.corner(main, cross, w, h);
            r.outline_rect(
                (x as f32 + 0.5, 2.0 * y as f32 + 1.0),
                (w as f32 - 1.0, 2.0 * (h as f32 - 1.0)),
                1.0,
            );
        }
        for (ei, path) in self.paths.iter().enumerate() {
            if path.len() < 2 {
                continue;
            }
            let edge = &self.flow.edges[ei];
            // косая линия — с лёгким изгибом: середина скругляется, как у mermaid
            let p = match self.skew_path(ei) {
                Some(mut d) => {
                    let mid = ((d[0].0 + d[1].0) / 2, (d[0].1 + d[1].1) / 2);
                    d.insert(1, mid);
                    d
                }
                _ => self.points(path),
            };
            let ends = self.ends(ei);
            // стрелка — треугольник на самой линии: она доходит до края
            // фигуры; знак (кружок, крест) — в клетке перед узлом
            let cut = |e: &Tip| match e.1 {
                End::Arrow | End::None => 0.0,
                _ => 1.0,
            };
            let pts: Vec<(f32, f32)> = shortened(&p, cut(&ends[0]), cut(&ends[1]))
                .iter()
                .map(|&(x, y)| (x + 0.5, 2.0 * y + 1.0))
                .collect();
            r.curve(&pts, BEND, edge.stroke, edge.stroke == Stroke::Dotted);
            r.arrow_tips(&pts, &[ends[0].1 == End::Arrow, ends[1].1 == End::Arrow]);
            // треугольник и ромбы — геометрией, по одному на конец: текстовый
            // знак рядом с ними удваивал наконечник
            for (k, e) in ends.iter().enumerate() {
                let poly = match e.1 {
                    End::Triangle => Some((false, 2.2, 1.3)),
                    End::Diamond => Some((false, 2.0, 1.6)),
                    End::DiamondFill => Some((true, 2.0, 1.6)),
                    _ => None,
                };
                let Some((fill, back, half)) = poly else {
                    continue;
                };
                // конец линии в пикселях (сырой, до укорачивания) и направление
                // внутрь линии: остриё полигона смотрит в узел
                let raw = if k == 0 {
                    path[0]
                } else {
                    path[path.len() - 1]
                };
                let there = if k == 0 {
                    path[1]
                } else {
                    path[path.len() - 2]
                };
                let (px, py) = (raw.0 as f32 + 0.5, 2.0 * raw.1 as f32 + 1.0);
                let mut u = (
                    there.0 as f32 - raw.0 as f32,
                    (there.1 - raw.1) as f32 * 2.0,
                );
                let len = (u.0 * u.0 + u.1 * u.1).sqrt();
                if len <= f32::EPSILON {
                    continue;
                }
                u.0 /= len;
                u.1 /= len;
                let perp = (-u.1, u.0);
                let base = (px + u.0 * back, py + u.1 * back);
                if e.1 == End::Triangle {
                    r.outline_poly(&[
                        (px, py),
                        (base.0 + perp.0 * half, base.1 + perp.1 * half),
                        (base.0 - perp.0 * half, base.1 - perp.1 * half),
                    ]);
                } else {
                    let pts = [
                        (px, py),
                        (base.0 + perp.0 * half, base.1 + perp.1 * half),
                        (px + u.0 * back * 2.0, py + u.1 * back * 2.0),
                        (base.0 - perp.0 * half, base.1 - perp.1 * half),
                    ];
                    if fill {
                        r.fill_poly(&pts);
                    }
                    r.outline_poly(&pts);
                }
            }
        }
        for (u, node) in self.flow.nodes.iter().enumerate() {
            let (x, y) = self.seat(u);
            shape(
                r,
                x,
                y,
                self.size[u].0 as isize,
                self.size[u].1 as isize,
                node.shape,
            );
        }
    }

    /// знаки поверх геометрии: заголовки подграфов, кружки и кресты
    /// наконечников, подписи рёбер, текст узлов
    fn signs(&self, g: &mut px::Grid, ink: &Inks, cv: &Canvas) {
        let signs = Style::default().with_color(ink.line.0, ink.line.1, ink.line.2);
        for (c, &(main, cross, len, wide)) in self.frames.iter().enumerate() {
            if wide == 0 {
                continue;
            }
            if let Some(title) = &self.flow.clusters[c].title {
                let (w, h) = if self.dir.vertical() {
                    (wide, len)
                } else {
                    (len, wide)
                };
                let (x, y) = self.corner(main, cross, w, h);
                // у вертикального потока заголовок на верхней стороне рамки,
                // у горизонтального — первой строкой внутри: сбоку строки нет
                let room = if self.dir.vertical() { 6 } else { 4 };
                let title = format!(" {} ", fit_to_width(title, w.saturating_sub(room)));
                let (tx, ty) = (x + 2, y + isize::from(!self.dir.vertical()));
                g.text(tx, ty, &title, Style::default().with_bold());
            }
        }
        for ei in 0..self.paths.len() {
            if self.paths[ei].len() < 2 {
                continue;
            }
            let skew = self.skew_path(ei);
            // точки пути: глиф ставится от них, а не от seat-сдвинутого
            // порта — тот уводил наконечник внутрь узла
            let p = self.points(&self.paths[ei]);
            for (k, (_port, end, _d)) in self.ends(ei).into_iter().enumerate() {
                match end {
                    End::None | End::Arrow => continue,
                    // ромбы и треугольники рисуются геометрией один раз:
                    // текстовый знак рядом с ними их удваивал
                    End::Circle | End::Cross => {}
                    _ => continue,
                }
                let ch = if end == End::Circle { '○' } else { 'x' };
                if p.len() < 2 {
                    continue;
                }
                // у косой линии клетка перед узлом — вдоль самой линии;
                // от порта один шаг К другому концу линии
                let at = match &skew {
                    Some(q) => {
                        let (here, there) = if k == 0 {
                            (q[0], q[1])
                        } else {
                            let n = q.len() - 1;
                            (q[n], q[n - 1])
                        };
                        (
                            here.0 + (there.0 - here.0).signum(),
                            here.1 + (there.1 - here.1).signum(),
                        )
                    }
                    _ => {
                        let (raw, there) = if k == 0 {
                            (p[0], p[1])
                        } else {
                            (p[p.len() - 1], p[p.len() - 2])
                        };
                        (
                            raw.0 + (there.0 - raw.0).signum(),
                            raw.1 + (there.1 - raw.1).signum(),
                        )
                    }
                };
                g.text(at.0, at.1, &ch.to_string(), signs);
            }
        }
        let mut taken = Vec::new();
        for (lines, x, y) in self.label_places(cv, &mut taken) {
            for (k, l) in lines.iter().enumerate() {
                g.text(x, y + k as isize, l, Style::default().with_italic());
            }
        }
        // кратности — один обход на все рёбра
        for (card, x, y) in self.card_places(cv) {
            g.text(x, y, &card, Style::default().with_italic());
        }
        for (u, node) in self.flow.nodes.iter().enumerate() {
            let (x, y) = self.seat(u);
            let (left, right, top) =
                text_seat(node.shape, x, y, self.size[u].0 as isize, self.room);
            for (k, l) in self.text[u].iter().enumerate() {
                let pad = ((right - left + 1 - str_width(l) as isize) / 2).max(0);
                g.text(left + pad, top + k as isize, l, Style::default());
            }
        }
    }

    /// точками: вся геометрия rasterизуется в суб-сетку терминала (Брайль),
    /// непрерывными линиями, без подложек; знаки — поверх
    fn paint(&self, cv: &Canvas, ink: &Inks) -> Vec<Line> {
        let (w, h) = self.canvas_size();
        let mut g = px::Grid::new(w, h);
        self.draw_geometry(&mut g);
        self.signs(&mut g, ink, cv);
        g.rows(ink.line)
    }

    /// суб-пикселями: геометрия rasterизуется в физические пиксели клетки
    /// со сглаживанием — картинка с прозрачным фоном; текст ложится поверх
    /// канва заполнителей: та же картинка, но ряды — по клеткам:
    /// знак/заполнитель/пусто. Заполнители только в границах картинки,
    /// ряды добиты до её низа и подрезаны под последний знак
    /// клетки канвы, пиксели и смещение обрезки — из них собираются
    /// заполнители и передача
    fn paint_placeholders(&self, cv: &Canvas, ink: &Inks, cell: (u16, u16)) -> Option<PhPic> {
        let (w, h) = self.canvas_size();
        let mut bm = Bitmap::new(w, h, cell);
        bm.ink(ink.line);
        self.draw_geometry(&mut bm);
        let mut g = px::Grid::new(w, h);
        self.signs(&mut g, ink, cv);
        // границы: нарисованное плюс знаки текста (зарезервированное под
        // подписи место пусто в пикселях), выровнены по клеткам
        let (cw, ch) = (usize::from(cell.0), usize::from(cell.1));
        let (px0, py0, px1, py1) = bm.content_bounds();
        let mut bx0 = px0;
        let mut by0 = py0;
        let mut bx1 = px1;
        let mut by1 = py1;
        for (x, y) in g.text_cells() {
            bx0 = bx0.min(x * cw);
            by0 = by0.min(y * ch);
            bx1 = bx1.max((x + 1) * cw);
            by1 = by1.max((y + 1) * ch);
        }
        bx0 = bx0 / cw * cw;
        by0 = by0 / ch * ch;
        bx1 = ((bx1 + cw - 1) / cw * cw).min(w * cw);
        by1 = ((by1 + ch - 1) / ch * ch).min(h * ch);
        if bx0 >= bx1 || by0 >= by1 {
            return None;
        }
        // холст непрозрачен: клетка заполнителя без фона блендится kitty
        // с цветом клетки, и пустой интерьер выходил сырыми знаками;
        // нарисованное не трогается, знаки — заливаются фоном
        bm.fill_transparent(ink.bg);
        for (x, y) in g.text_cells() {
            bm.fill_cell(x, y, ink.bg);
        }
        let (rgba, px_w, px_h) = bm.crop_to(bx0, by0, bx1, by1);
        let dx = bx0;
        let dy = by0;
        let (gcols, grows) = (px_w / cw, px_h / ch);
        let (cells, rgba, pad_w, pad_h) = placeholder_cells(
            &g,
            w,
            (dx / cw, dy / ch, gcols, grows),
            ink.line,
            &rgba,
            (px_w, px_h),
            cell,
        )?;
        Some((cells, rgba, pad_w, pad_h, dx, dy))
    }

    fn paint_image(
        &self,
        cv: &Canvas,
        ink: &Inks,
        cell: (u16, u16),
    ) -> (Vec<u8>, usize, usize, usize, usize, Vec<Line>) {
        let (w, h) = self.canvas_size();
        let mut bm = Bitmap::new(w, h, cell);
        bm.ink(ink.line);
        self.draw_geometry(&mut bm);
        let mut g = px::Grid::new(w, h);
        self.signs(&mut g, ink, cv);
        // под знаками пикселей не остаётся: рамка не светится сквозь
        // заголовок подграфа, линия — сквозь подпись
        for (x, y) in g.text_cells() {
            bm.wipe_cell(x, y);
        }
        // границы знаков — в обрезку: зарезервированное под подписи место
        // пусто в пикселях, без этого подписи выходят за край картинки
        let extra = {
            let (cw, ch) = (usize::from(cell.0), usize::from(cell.1));
            g.text_cells()
                .fold(None, |acc: Option<(usize, usize, usize, usize)>, (x, y)| {
                    let (ex0, ey0, ex1, ey1) = acc.unwrap_or((x * cw, y * ch, 0, 0));
                    Some((
                        ex0.min(x * cw),
                        ey0.min(y * ch),
                        ex1.max((x + 1) * cw),
                        ey1.max((y + 1) * ch),
                    ))
                })
        };
        let (rgba, px_w, px_h, dx, dy) = bm.trimmed(extra);
        let mut rows = g.rows(ink.line);
        // текст обязан простираться до низа картинки: ряды контуров без
        // знаков иначе выпадают из потока, и следующий абзац ложится на
        // картинку
        let img_rows = (dy + px_h) / usize::from(cell.1);
        if rows.len() < img_rows {
            rows.resize(img_rows, Vec::new());
        }
        // ряды ниже и картинки, и текста — не часть рисунка
        let last_text = rows
            .iter()
            .rposition(|r| !r.is_empty())
            .map_or(0, |i| i + 1);
        rows.truncate(last_text.max(img_rows));
        (rgba, px_w, px_h, dx, dy, rows)
    }

    /// концы ребра: клетка узла, в которую оно приходит, что там стоит и
    /// куда ребро идёт. Порт, оставленный раскладкой вне фигуры (место под
    /// знак сбоку), возвращается на её край
    fn ends(&self, ei: usize) -> [Tip; 2] {
        let p = self.points(&self.paths[ei]);
        let edge = &self.flow.edges[ei];
        if p.len() < 2 {
            return [((0, 0), End::None, (0, 0)); 2];
        }
        let into = |a: (isize, isize), b: (isize, isize)| (b.0 - a.0, b.1 - a.1);
        let seat = |u: usize, at: (isize, isize), d: (isize, isize)| {
            let (x, y) = self.seat(u);
            let (w, h) = (self.size[u].0 as isize, self.size[u].1 as isize);
            let mut c = at;
            for _ in 0..2 {
                let inside = c.0 >= x && c.0 < x + w && c.1 >= y && c.1 < y + h;
                if inside || d == (0, 0) {
                    break;
                }
                c = (c.0 + d.0.signum(), c.1 + d.1.signum());
            }
            c
        };
        let (first, last) = (p[1], p[p.len() - 2]);
        let (d0, d1) = (into(first, p[0]), into(last, p[p.len() - 1]));
        [
            (seat(edge.from, p[0], d0), edge.start, d0),
            (seat(edge.to, p[p.len() - 1], d1), edge.end, d1),
        ]
    }

    /// угол фигуры узла `u` на экране
    fn seat(&self, u: usize) -> (isize, isize) {
        let (w, h) = self.size[u];
        self.corner(self.rank_top[self.rank[u]], self.items[u].cross, w, h)
    }

    fn label_fits(&self, cv: &Canvas, lines: &[String], x: isize, y: isize) -> bool {
        lines
            .iter()
            .enumerate()
            .all(|(k, l)| cv.blank_rect(x, y + k as isize, str_width(l), 1))
    }

    fn label(&self, cv: &mut Canvas, lines: &[String], x: isize, y: isize) {
        for (k, l) in lines.iter().enumerate() {
            cv.text(x, y + k as isize, l, Pen::Label);
        }
    }
}

/// маршрут в клетках (дробная клетка — точка между центрами) без первых
/// `head` и последних `tail` клеток: там стоит знак наконечника, линия
/// приходит к краю его клетки
fn shortened(p: &[(isize, isize)], head: f32, tail: f32) -> Vec<(f32, f32)> {
    // направление по оси: у `signum` ноль даёт единицу
    let way = |d: f32| {
        if d > 0.0 {
            1.0
        } else if d < 0.0 {
            -1.0
        } else {
            0.0
        }
    };
    let mut pts: Vec<(f32, f32)> = p.iter().map(|&(x, y)| (x as f32, y as f32)).collect();
    for (cut, first) in [(tail, false), (head, true)] {
        if first {
            pts.reverse();
        }
        let mut left = cut;
        while pts.len() > 1 {
            let (a, b) = (pts[pts.len() - 2], pts[pts.len() - 1]);
            let len = (b.0 - a.0).abs() + (b.1 - a.1).abs();
            if len > left {
                let last = pts.last_mut().expect("непусто");
                *last = (b.0 + way(a.0 - b.0) * left, b.1 + way(a.1 - b.1) * left);
                break;
            }
            left -= len;
            pts.pop();
        }
        if first {
            pts.reverse();
        }
    }
    pts
}

/// где лежат строки узла: (крайняя левая клетка, крайняя правая, верхняя
/// строка). Цилиндр и ромб держат текст на строку ниже — над ним их верх.
/// `room` — поля вокруг подписи: текст по центру фигуры
fn text_seat(shape: Shape, x: isize, y: isize, w: isize, room: usize) -> (isize, isize, isize) {
    let r = x + w - 1;
    match shape {
        Shape::Subroutine => (x + 2, r - 2, y + 1 + room as isize),
        Shape::Cylinder | Shape::Decision => (x + 1, r - 1, y + 2 + room as isize),
        _ => (x + 1, r - 1, y + 1 + room as isize),
    }
}

/// ширина самой длинной строки
fn widest(lines: &[String]) -> usize {
    lines.iter().map(|l| str_width(l)).max().unwrap_or(0)
}

/// ширина заголовка подграфа одной строкой
fn title_width(title: &str) -> usize {
    str_width(&wrap(title, TITLE_WRAP).concat())
}

/// клеток от угла фигуры до крайнего порта: два там, где сторона фигуры
/// кончается знаком — скруглением или скосом. Сверху и снизу это все фигуры
/// со скосом, сбоку — цилиндр (угол стоит на второй строке) и ромб (сбоку у
/// него только ряд с носиком)
fn side_pad(shape: Shape, vertical: bool) -> usize {
    match (vertical, shape) {
        (
            true,
            Shape::Stadium | Shape::Cylinder | Shape::Circle | Shape::Hexagon | Shape::Decision,
        ) => 2,
        (false, Shape::Cylinder | Shape::Decision) => 2,
        _ => 1,
    }
}

fn port_pad(l: &Layout, u: usize) -> isize {
    side_pad(l.flow.nodes[u].shape, l.dir.vertical()) as isize
}

/// сбоку у фигуры не линия, а знак — скобка, носик — или двойная черта:
/// ребро не заходит на неё, его линия и наконечник стоят рядом. `size` —
/// ширина и высота фигуры на экране
fn glyph_side(shape: Shape, size: (usize, usize)) -> bool {
    match shape {
        Shape::Stadium | Shape::Subroutine => true,
        Shape::Circle => size.1 == 3 && size.0 <= 9,
        Shape::Decision => true,
        _ => false,
    }
}

/// порты по возрастающим `want`. Желание внутри `lo..=hi` сбывается и становится
/// якорем; остальные встают между якорями цепочкой по центру узла `mid`.
/// `need[j] + 1` — на сколько клеток линия `j` должна отстоять от соседней:
/// три, а у ребра с подписью — столько, чтобы подпись поместилась сбоку.
/// С якорем не помещается — веер без якоря; и так тесно — линии сближаются,
/// сначала все порты разные; не выходит и так — крайние делят один порт
fn spread(want: &[isize], need: &[isize], lo: isize, hi: isize, mid: isize) -> Vec<isize> {
    let k = want.len();
    if k == 0 {
        return Vec::new();
    }
    let inside: Vec<bool> = want.iter().map(|&w| (lo..=hi).contains(&w)).collect();
    let anchored = |on: bool| inside.iter().map(|&x| on && x).collect::<Vec<bool>>();
    let (p, fits) = ports(want, need, lo, hi, mid, &anchored(true), false);
    if fits {
        return p;
    }
    let (p, fits) = ports(want, need, lo, hi, mid, &anchored(false), false);
    if fits {
        return p;
    }
    let (p, fits) = ports(want, need, lo, hi, mid, &anchored(false), true);
    if fits {
        return p;
    }
    ports(want, need, lo, hi, mid, &anchored(true), true).0
}

/// порты при данных якорях и расстояниях; `false` — они не помещаются
/// в `lo..=hi`, позиции тогда сжаты к краям
fn ports(
    want: &[isize],
    need: &[isize],
    lo: isize,
    hi: isize,
    mid: isize,
    fixed: &[bool],
    tight: bool,
) -> (Vec<isize>, bool) {
    let k = want.len();
    // расстояние между линиями j − 1 и j
    let gap = |j: usize| {
        if tight {
            2
        } else {
            need[j - 1].max(need[j]).max(2)
        }
    };
    // длина цепочки a..=b
    let span = |a: usize, b: usize| (a + 1..=b).map(gap).sum::<isize>();
    let mut p = vec![mid; k];
    // якоря — по порядку, между ними остаётся место для остальных
    let mut prev: Option<usize> = None;
    for j in 0..k {
        if fixed[j] {
            p[j] = match prev {
                Some(a) => want[j].max(p[a] + span(a, j)),
                None => want[j],
            };
            prev = Some(j);
        }
    }
    let mut next: Option<usize> = None;
    for j in (0..k).rev() {
        if fixed[j] {
            if let Some(b) = next {
                p[j] = p[j].min(p[b] - span(j, b));
            }
            next = Some(j);
        }
    }
    // остальные — цепочкой по центру, между якорями
    let mut fits = true;
    let mut a = 0;
    while a < k {
        if fixed[a] {
            fits &= (lo..=hi).contains(&p[a]);
            a += 1;
            continue;
        }
        let mut b = a;
        while b + 1 < k && !fixed[b + 1] {
            b += 1;
        }
        let low = if a > 0 { p[a - 1] + gap(a) } else { lo };
        let high = if b + 1 < k { p[b + 1] - gap(b + 1) } else { hi };
        let s = span(a, b);
        fits &= high - low >= s;
        let mut chain = vec![(mid - s / 2).clamp(low, (high - s).max(low))];
        for j in a + 1..=b {
            chain.push(chain[j - a - 1] + gap(j));
        }
        p[a..=b].copy_from_slice(&chain);
        a = b + 1;
    }
    for x in &mut p {
        *x = (*x).clamp(lo, hi);
    }
    (p, fits)
}

/// номера заполнителей на `cells` клеток подряд (1-based) и сколько
/// прозрачных полос при этом пропущено. Номер, к которому терминал не
/// приклеит диакритику, не выдаётся ни одной клетке: он занят полосой, и
/// картинка в этом месте пуста. Кончились номера таблицы — `None` (схема не
/// кодируется клетками, рисуется точками)
fn cell_numbers(cells: usize) -> Option<(Vec<usize>, usize)> {
    let mut nums = Vec::with_capacity(cells);
    let mut pads = 0;
    for k in 1..=crate::render_terminal::DIACRITICS {
        if nums.len() == cells {
            return Some((nums, pads));
        }
        if crate::render_terminal::diacritic_joins(k) {
            nums.push(k);
        } else {
            pads += 1;
        }
    }
    None
}

/// общая сборка живого экрана из сетки знаков и пикселей (для всех типов
/// диаграмм): заполнители с номерами без негодных — диакритика такого номера
/// не приклеится, — на месте пропущенного номера в картинке остаётся
/// прозрачная полоса. `inside` — прямоугольник картинки в клетках канвы
/// (левая, верхняя, колонок, рядов); `rgba` и `px` — пиксели до полос.
/// `None` — номеров таблицы не хватает, схема рисуется точками
pub(crate) fn placeholder_cells(
    grid: &px::Grid,
    w: usize,
    inside: (usize, usize, usize, usize),
    ink: (u8, u8, u8),
    rgba: &[u8],
    px: (usize, usize),
    cell: (u16, u16),
) -> Option<PlaceholderParts> {
    let (cw, ch) = (usize::from(cell.0), usize::from(cell.1));
    let (cx0, cy0, gcols, grows) = inside;
    let (col_num, col_pads) = cell_numbers(gcols)?;
    let (row_num, row_pads) = cell_numbers(grows)?;
    let (pad_w, pad_h) = (px.0 + col_pads * cw, px.1 + row_pads * ch);
    let rgba = if col_pads + row_pads > 0 {
        pad_image(rgba, px, (cw, ch), &col_num, &row_num, (pad_w, pad_h))
    } else {
        rgba.to_vec()
    };
    let cx1 = cx0 + gcols;
    let cy1 = cy0 + grows;
    let mut rows = grid.rows(ink);
    let img_rows = cy0 + grows;
    if rows.len() < img_rows {
        rows.resize(img_rows, Vec::new());
    }
    let last_text = rows
        .iter()
        .rposition(|r| !r.is_empty())
        .map_or(0, |i| i + 1);
    rows.truncate(last_text.max(img_rows));
    let mut cells = Vec::with_capacity(rows.len());
    for y in 0..rows.len() {
        let mut cells_row = Vec::with_capacity(w);
        for x in 0..w {
            let inside = x >= cx0 && x < cx1 && y >= cy0 && y < cy1;
            cells_row.push(match grid.sign_at(x, y) {
                Some((st, t)) if !t.is_empty() => super::Pc::Sign(*st, t.clone()),
                // хвост широкого знака: клетка занята половиной глифа
                Some(_) => super::Pc::Ghost,
                _ if inside => super::Pc::Ph {
                    img_row: row_num[y - cy0],
                    img_col: col_num[x - cx0],
                },
                _ => super::Pc::Blank,
            });
        }
        cells.push(cells_row);
    }
    Some((cells, rgba, pad_w, pad_h))
}

/// картинка с прозрачными полосами на месте пропущенных номеров: клетка
/// сетки встаёт по своему номеру, а не подряд, — иначе пиксели уехали бы
/// относительно знаков
fn pad_image(
    rgba: &[u8],
    src: (usize, usize),
    cell: (usize, usize),
    col_num: &[usize],
    row_num: &[usize],
    dst: (usize, usize),
) -> Vec<u8> {
    let ((sw, sh), (cw, ch), (dw, dh)) = (src, cell, dst);
    debug_assert_eq!(sw, col_num.len() * cw, "ширина картинки не по клеткам");
    debug_assert_eq!(sh, row_num.len() * ch, "высота картинки не по клеткам");
    let mut out = vec![0u8; dw * dh * 4];
    for (i, &rn) in row_num.iter().enumerate() {
        let y = (rn - 1) * ch;
        for (j, &cn) in col_num.iter().enumerate() {
            let x = (cn - 1) * cw;
            for r in 0..ch {
                let from = ((i * ch + r) * sw + j * cw) * 4;
                let to = ((y + r) * dw + x) * 4;
                out[to..to + cw * 4].copy_from_slice(&rgba[from..from + cw * 4]);
            }
        }
    }
    out
}

fn tip(cv: &mut Canvas, at: (isize, isize), end: End, d: (isize, isize)) {
    let ch = match end {
        End::None => return,
        End::Arrow => arrow(d),
        End::Circle => '○',
        End::Cross => 'x',
        // в текстовом канве это единственный рисунок наконечника:
        // геометрия (Брайль) есть только у цветных профилей
        End::Triangle => '△',
        End::Diamond => '◇',
        End::DiamondFill => '◆',
    };
    cv.put(at.0, at.1, ch, Pen::Line);
}

fn arrow(d: (isize, isize)) -> char {
    if d.0 > 0 {
        '►'
    } else if d.0 < 0 {
        '◄'
    } else if d.1 > 0 {
        '▼'
    } else {
        '▲'
    }
}

pub(crate) fn frame(cv: &mut Canvas, x: isize, y: isize, r: isize, b: isize) {
    cv.hline(x, r, y, Stroke::Solid);
    cv.hline(x, r, b, Stroke::Solid);
    cv.vline(x, y, b, Stroke::Solid);
    cv.vline(r, y, b, Stroke::Solid);
}

/// перенос по словам до `max` клеток; слово длиннее целой строки режется
pub(crate) fn wrap(text: &str, max: usize) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    for para in text.split('\n') {
        let mut line = String::new();
        let mut width = 0usize;
        for word in para.split_whitespace() {
            let mut rest = word;
            while !rest.is_empty() {
                let started = !line.is_empty();
                // сколько клеток осталось в строке — с учётом пробела перед словом
                let free = max.saturating_sub(width + usize::from(started));
                if started && str_width(rest) > free {
                    // в начатую строку не влезает: закрыть её и начать заново
                    lines.push(std::mem::take(&mut line));
                    width = 0;
                    continue;
                }
                // слово целиком — или, если оно длиннее строки, сколько влезает
                let (head, tail) = if str_width(rest) <= free {
                    (rest, "")
                } else {
                    cut(rest, max)
                };
                if started {
                    line.push(' ');
                    width += 1;
                }
                line.push_str(head);
                width += str_width(head);
                rest = tail;
            }
        }
        lines.push(line);
    }
    while lines.first().is_some_and(|l| l.is_empty()) {
        lines.remove(0);
    }
    while lines.last().is_some_and(|l| l.is_empty()) {
        lines.pop();
    }
    if lines.is_empty() {
        lines.push(String::new());
    }
    lines
}

/// начало строки не шире `max` клеток (хотя бы один знак) и остаток
fn cut(s: &str, max: usize) -> (&str, &str) {
    let mut end = 0;
    let mut w = 0usize;
    for (i, c) in s.char_indices() {
        w += char_width(c);
        if w > max && i > 0 {
            break;
        }
        end = i + c.len_utf8();
    }
    s.split_at(end)
}

#[cfg(test)]
mod tests {
    use super::super::flow::parse;
    use super::*;

    const CORPUS: &[&str] = &[
        "graph TD\n  A --> B --> C\n  A --> C\n  B --> D\n  C --> D\n",
        "flowchart TD\n  A --> B --> C --> D\n  C -.-> B\n  D --> A\n",
        "flowchart TD\n  S --> A & B & C\n  A & B & C --> T\n",
        "flowchart TB\n  c1-->a2\n  subgraph one\n  a1-->a2\n  end\n  subgraph two\n  b1-->b2\n  end\n  subgraph three\n  c1-->c2\n  end\n",
        "graph LR\n  A[Start] --> B{Ready?}\n  B -- yes --> C[Go]\n  B -- no --> A\n",
        "flowchart TD\n  A[Alpha] --> E[Echo]\n  A --> B[Bravo]\n  B --> E\n  A[Alpha with a very long label that wraps] --> C\n  C --> D((ok))\n  D == heavy ==> E\n",
    ];

    /// довести раскладку до маршрутов
    fn laid(src: &str, dir: Dir, roomy: bool, check: impl FnOnce(&Layout)) {
        let flow = parse(src).unwrap();
        let mut l = Layout::new(&flow, dir, roomy);
        l.build()
            .unwrap_or_else(|| panic!("схема разложилась: {src}"));
        check(&l);
    }

    /// клетки заполнителей без полностью прозрачных пикселей: на прозрачной
    /// клетке kitty не показывает фрагмент — заполнитель выходит сырыми
    /// знаками, поэтому холст под клетками залит фоном (`fill_transparent`).
    /// Края сглаживания полупрозрачны — не в счёт; пропуски-полосы прозрачны
    /// целиком — kitty их не показывает
    #[test]
    fn placeholder_cells_are_opaque() {
        let flow = parse("flowchart TD\n  A --> B{OK?}\n  B -->|yes| C[(Store)]\n").unwrap();
        let mut l = Layout::new(&flow, Dir::Tb, true);
        l.build().unwrap();
        let (w, h) = l.canvas_size();
        let mut cv = Canvas::new(w, h);
        l.draw_edges(&mut cv);
        l.draw_nodes(&mut cv);
        l.draw_clusters(&mut cv);
        l.draw_labels(&mut cv);
        let (cells, rgba, px_w, px_h, ..) = l
            .paint_placeholders(&cv, &Inks::new((24, 24, 24)), (10, 20))
            .expect("нарисована");
        assert_eq!(rgba.len(), px_w * px_h * 4);
        let (cw, ch) = (10usize, 20usize);
        let mut ph = 0usize;
        for row in &cells {
            for c in row {
                let crate::mermaid::Pc::Ph { img_row, img_col } = c else {
                    continue;
                };
                ph += 1;
                let (x0, y0) = ((img_col - 1) * cw, (img_row - 1) * ch);
                for y in y0..y0 + ch {
                    for x in x0..x0 + cw {
                        assert_ne!(
                            rgba[(y * px_w + x) * 4 + 3],
                            0,
                            "прозрачный пиксель в заполнителе ({img_row}, {img_col}) на ({x}, {y})"
                        );
                    }
                }
            }
        }
        assert!(ph > 10, "заполнителей всего {ph}");
    }

    #[test]
    fn every_item_lies_in_exactly_one_rank() {
        for src in CORPUS {
            for dir in [Dir::Tb, Dir::Bt, Dir::Lr, Dir::Rl] {
                for roomy in [false, true] {
                    laid(src, dir, roomy, |l| {
                        let mut seen = vec![0usize; l.items.len()];
                        for (k, level) in l.ranks.iter().enumerate() {
                            for &it in level {
                                assert_eq!(l.items[it].rank, k, "{src}");
                                seen[it] += 1;
                            }
                        }
                        assert!(seen.iter().all(|&n| n == 1), "{src} {dir:?}: {seen:?}");
                    });
                }
            }
        }
    }

    #[test]
    fn nodes_never_overlap_and_stay_inside() {
        for src in CORPUS {
            for dir in [Dir::Tb, Dir::Lr] {
                for roomy in [false, true] {
                    laid(src, dir, roomy, |l| {
                        for level in &l.ranks {
                            for pair in level.windows(2) {
                                let (a, b) = (&l.items[pair[0]], &l.items[pair[1]]);
                                assert!(
                                    b.cross >= a.cross + a.wide as isize,
                                    "{src} {dir:?}: {a:?} и {b:?}"
                                );
                            }
                        }
                        for it in &l.items {
                            assert!(
                                it.cross >= 0 && it.cross + it.wide as isize <= l.cross_len,
                                "{src}"
                            );
                        }
                        // рамки подграфов — внутри рисунка и не уже своих элементов
                        for &(main, cross, len, wide) in &l.frames {
                            if wide > 0 {
                                assert!(main >= 0 && cross >= 0, "{src}");
                                assert!(cross + wide as isize <= l.cross_len, "{src}");
                                assert!(main + len as isize <= l.main_len, "{src}");
                            }
                        }
                    });
                }
            }
        }
    }

    #[test]
    fn routes_stay_inside_the_picture() {
        for src in CORPUS {
            for dir in [Dir::Tb, Dir::Bt, Dir::Lr, Dir::Rl] {
                for roomy in [false, true] {
                    laid(src, dir, roomy, |l| {
                        for path in &l.paths {
                            for &(m, c) in path {
                                assert!((0..l.main_len).contains(&m), "{src} {dir:?}: {path:?}");
                                assert!((0..l.cross_len).contains(&c), "{src} {dir:?}: {path:?}");
                            }
                        }
                    });
                }
            }
        }
    }

    /// пикселями текст узлов стоит в тех же строках, что линиями той же
    /// раскладки; подпись ребра при косой линии рисуется
    #[test]
    fn pixel_text_matches_lines() {
        let flow = parse("flowchart TD\n  A[Start] --> B{OK?}\n  B -->|yes| C[Process]\n").unwrap();
        let mut l = Layout::new(&flow, Dir::Tb, true);
        l.build().unwrap();
        l.skew = true;
        let (w, h) = l.canvas_size();
        let mut cv = Canvas::new(w, h);
        l.draw_edges(&mut cv);
        l.draw_nodes(&mut cv);
        l.draw_clusters(&mut cv);
        l.draw_labels(&mut cv);
        let mut lines_rows = cv.rows();
        let mut px_rows = l.paint(&cv, &Inks::new((0, 0, 0)));
        while lines_rows.last().is_some_and(|r| r.is_empty()) {
            lines_rows.pop();
        }
        while px_rows.last().is_some_and(|r| r.is_empty()) {
            px_rows.pop();
        }
        assert_eq!(px_rows.len(), lines_rows.len());
        let flat =
            |row: &[(Style, String)]| row.iter().map(|(_, t)| t.as_str()).collect::<String>();
        for u in 0..flow.nodes.len() {
            let (x, y) = l.seat(u);
            let (_, _, top) = text_seat(flow.nodes[u].shape, x, y, l.size[u].0 as isize, l.room);
            for (k, line) in l.text[u].iter().enumerate() {
                let row = (top + k as isize) as usize;
                assert!(flat(&lines_rows[row]).contains(line.as_str()));
                assert!(flat(&px_rows[row]).contains(line.as_str()));
            }
        }
        assert!(px_rows.iter().any(|r| flat(r).contains("yes")));
    }

    #[test]
    fn ranks_follow_the_edges() {
        let flow = parse("graph TD\n  A --> B --> D\n  A --> C --> D\n").unwrap();
        let mut l = Layout::new(&flow, Dir::Tb, false);
        l.rank_nodes().unwrap();
        // узлы нумеруются по порядку появления: A, B, D, C
        assert_eq!(l.rank, [0, 1, 2, 1]);
        // ребро в уже готовый узел — не назад: слой цели ниже (C раньше B)
        let flow = parse("graph TD\n  A --> B --> D\n  A --> C\n  C --> B\n").unwrap();
        let mut l = Layout::new(&flow, Dir::Tb, false);
        l.rank_nodes().unwrap();
        assert_eq!(l.rank, [0, 2, 3, 1]);
        assert!(!l.back.iter().any(|&b| b));
        // цикл: обратное ребро найдено
        let flow = parse("graph TD\n  A --> B --> C\n  C --> A\n").unwrap();
        let mut l = Layout::new(&flow, Dir::Tb, false);
        l.rank_nodes().unwrap();
        assert_eq!(l.back, [false, false, true]);
        assert_eq!(l.rank, [0, 1, 2]);
    }

    #[test]
    fn port_spread() {
        // веер без попаданий — симметричен середине узла
        assert_eq!(spread(&[5, 14, 23], &[2, 2, 2], 10, 18, 14), [12, 14, 16]);
        // среднее желание исполнено — якорь, остальные вокруг
        assert_eq!(spread(&[5, 14, 23], &[2, 2, 2], 1, 9, 5), [5, 7, 9]);
        // подписи: линии расходятся под них
        assert_eq!(spread(&[5, 16, 28], &[6, 6, 8], 8, 22, 15), [8, 14, 22]);
        // тесно: порты прижимаются к краям
        assert_eq!(spread(&[0, 0, 0, 0], &[2, 2, 2, 2], 0, 3, 1), [0, 2, 3, 3]);
        assert_eq!(spread(&[9], &[2], 2, 6, 4), [4]);
        assert!(spread(&[], &[], 0, 1, 0).is_empty());
    }

    #[test]
    fn label_wrap() {
        assert_eq!(
            wrap("Alpha with a very long label that wraps", 24),
            ["Alpha with a very long", "label that wraps"]
        );
        // слово длиннее строки режется, короткое переносится целиком
        assert_eq!(wrap("abcdefghij", 4), ["abcd", "efgh", "ij"]);
        assert_eq!(wrap("one two three", 7), ["one two", "three"]);
        assert_eq!(wrap("Two\nlines", 24), ["Two", "lines"]);
        assert_eq!(wrap("  ", 24), [""]);
        // широкий знак — две клетки
        // 12 клеток в строку из 5 — по два знака
        assert_eq!(wrap("中文中文中文", 5), ["中文", "中文", "中文"]);
    }

    #[test]
    fn arrow_glyphs() {
        assert_eq!(arrow((0, 1)), '▼');
        assert_eq!(arrow((0, -1)), '▲');
        assert_eq!(arrow((3, 0)), '►');
        assert_eq!(arrow((-2, 0)), '◄');
    }

    /// номера клеток идут подряд, пока номер приклеивается к заполнителю;
    /// негодный номер пропускается полосой, а не выдаётся клетке
    #[test]
    fn cell_numbers_pad_the_unjoinable() {
        assert_eq!(cell_numbers(0), Some((vec![], 0)));
        let (nums, pads) = cell_numbers(30).unwrap();
        assert_eq!(nums, (1..=30).collect::<Vec<_>>());
        assert_eq!(pads, 0);
        let (nums, pads) = cell_numbers(31).unwrap();
        assert_eq!(nums[30], 32, "31 занят полосой");
        assert_eq!(pads, 1);
        // номеров таблицы хватает ровно до последнего годного: 298 сам
        // негодный, поэтому последняя клетка получает 297, а следующая за
        // её пределом — уже нет, схема рисуется точками
        let room = crate::render_terminal::DIACRITICS;
        let unjoinable = crate::render_terminal::UNJOINABLE.len();
        let usable = room - unjoinable;
        let (nums, pads) = cell_numbers(usable).unwrap();
        assert_eq!(nums.len(), usable);
        assert_eq!(*nums.last().unwrap(), room - 1);
        assert_eq!(pads, unjoinable - 1);
        assert_eq!(cell_numbers(usable + 1), None);
    }
}
