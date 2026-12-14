//! Mermaid: диаграммы в заборах ```mermaid.
//!
//! Без сторонних библиотек: собственные разбор, раскладка и рисунок.
//! Геометрия одна — контуры фигур, рёбра, наконечники — а поверхности две:
//! точки суб-сетки терминала (знаки Брайля) и физические пиксели картинки
//! (graphics protocol терминала). Что не разобралось, не поддерживается или не
//! влезло в ширину — исходник обычным блоком кода (решает рендерер), никогда
//! не ошибка.

mod architecture;
mod bitmap;
mod block;
mod c4;
mod canvas;
mod class;
mod dots;
mod er;
mod flow;
mod gantt;
mod gitgraph;
mod info;
mod journey;
mod kanban;
mod label;
mod layout;
mod mindmap;
mod packet;
mod pie;
mod quadrant;
mod radar;
mod requirement;
mod sankey;
pub(crate) mod seq;
mod state;
mod surface;
mod timeline;
mod xychart;
mod zenuml;

use crate::ansi::Style;

use canvas::Stroke;
use dots::Inks;
use flow::Shape;

/// Диаграммы в документе: нарисованные или исходник как есть.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MermaidMode {
    Render,
    Source,
}

impl MermaidMode {
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "render" => Some(Self::Render),
            "source" => Some(Self::Source),
            _ => None,
        }
    }
}

/// нарисованная диаграмма построчно; каждая строка — отрезки «стиль + текст»,
/// ширина строки в клетках — сумма ширин отрезков
pub type Picture = Vec<Vec<(Style, String)>>;

/// поверхность для геометрии схемы: точки суб-сетки терминала (Брайль) или
/// физические пиксели картинки. Координаты — в единицах рисунка: клетка по
/// горизонтали, её половина по вертикали
pub(crate) trait Raster {
    /// линия по ломаной; `radius` — предел скругления углов
    fn curve(&mut self, pts: &[(f32, f32)], radius: f32, stroke: Stroke, dash: bool);
    fn line(&mut self, a: (f32, f32), b: (f32, f32));
    fn outline_rect(&mut self, at: (f32, f32), size: (f32, f32), r: f32);
    fn outline_oval(&mut self, cx: f32, cy: f32, rx: f32, ry: f32);
    fn outline_poly(&mut self, pts: &[(f32, f32)]);
    /// стрелки на концах ломаной: где `true` — треугольник остриём наружу
    fn arrow_tips(&mut self, pts: &[(f32, f32)], ends: &[bool; 2]);
    /// залить полигон: закрашенный ромб композиции класс-диаграмм
    fn fill_poly(&mut self, pts: &[(f32, f32)]);
}

/// фигура узла: прямоугольник `(x, y, w, h)` клеток, контур через центры
/// краевых клеток — там рёбра подходят к фигуре. Нутро не красится:
/// рисунок — чистые линии
pub(crate) fn shape<R: Raster>(r: &mut R, x: isize, y: isize, w: isize, h: isize, form: Shape) {
    let (x0, y0) = (x as f32 + 0.5, 2.0 * y as f32 + 1.0);
    let (w, h) = (w as f32 - 1.0, 2.0 * (h as f32 - 1.0));
    let (cx, cy) = (x0 + w / 2.0, y0 + h / 2.0);
    match form {
        Shape::Decision => r.outline_poly(&[(cx, y0), (x0 + w, cy), (cx, y0 + h), (x0, cy)]),
        Shape::Hexagon => r.outline_poly(&[
            (x0 + 1.0, y0),
            (x0 + w - 1.0, y0),
            (x0 + w, cy),
            (x0 + w - 1.0, y0 + h),
            (x0 + 1.0, y0 + h),
            (x0, cy),
        ]),
        Shape::Stadium => r.outline_rect((x0, y0), (w, h), h / 2.0),
        // короткий текст — овал; длинный не помещается в круг, и фигура
        // скругляется, как стадион
        Shape::Circle if h == 4.0 && w <= 9.0 => r.outline_oval(cx, cy, w / 2.0, h / 2.0),
        Shape::Circle => r.outline_rect((x0, y0), (w, h), h / 2.0),
        Shape::Cylinder => cylinder(r, x0, y0, w, h),
        Shape::Rounded => r.outline_rect((x0, y0), (w, h), SOFTER),
        // двойные бока: линия в клетке от края
        Shape::Subroutine => {
            r.outline_rect((x0, y0), (w, h), SOFT);
            for col in [x0 + 1.0, x0 + w - 1.0] {
                r.line((col, y0 + 0.1), (col, y0 + h - 0.1));
            }
        }
        // точка начала/конца: маленький кружок в середине клетки-узла;
        // вертикальная единица — полклетки, поэтому ry вдвое шире rx
        Shape::Dot => r.outline_oval(x0 + w / 2.0, y0 + h / 2.0, 0.4, 0.8),
        // полоса fork/join: толстая линия поперёк середины
        Shape::Bar if h > w => r.line((x0 + w / 2.0, y0 + 0.4), (x0 + w / 2.0, y0 + h - 0.4)),
        Shape::Bar => r.line((x0 + 0.4, y0 + h / 2.0), (x0 + w - 0.4, y0 + h / 2.0)),
        Shape::Rect => r.outline_rect((x0, y0), (w, h), SOFT),
    }
}

/// цилиндр: бока, верхний овал целиком и низ — его нижняя половина
fn cylinder<R: Raster>(r: &mut R, x0: f32, y0: f32, w: f32, h: f32) {
    use std::f32::consts::PI;
    let (cx, rx, ry) = (x0 + w / 2.0, w / 2.0, 0.8);
    let (top, low) = (y0 + ry, y0 + h - ry);
    r.outline_oval(cx, top, rx, ry);
    r.line((x0, top), (x0, low));
    r.line((x0 + w, top), (x0 + w, low));
    let arc: Vec<(f32, f32)> = (0..=16)
        .map(|k| {
            let a = PI * k as f32 / 16.0;
            (cx + rx * a.cos(), low + ry * a.sin())
        })
        .collect();
    r.curve(&arc, 0.0, Stroke::Solid, false);
}

const SOFT: f32 = 0.45;
const SOFTER: f32 = 1.2;

/// клетка строки превью с заполнителем: знак текста, заполнитель или пусто
#[derive(Debug, Clone)]
pub enum Pc {
    /// знак текста (может нести объединяющие за собой)
    Sign(Style, String),
    /// заполнитель U+10EEEE: ряд и колонка в сетке картинки (1-based)
    Ph { img_row: usize, img_col: usize },
    /// хвост широкого знака: правая половина глифа — печатать ничего нельзя,
    /// любой знак здесь (пробел или заполнитель) сдвигает хвост строки
    Ghost,
    /// пустая клетка: вне картинки — печатается пробелом
    Blank,
}

/// картинка живого экрана: строки клеток и готовая передача картинки
/// терминалу (транзит + виртуальное размещение, один escape на схему)
pub struct PlaceholderPicture {
    /// клеток канвы по горизонтали — центр ведётся по ней
    pub cols: usize,
    pub id: u32,
    pub rows: Vec<Vec<Pc>>,
    pub tx: String,
}

fn fnv1a(parts: &[&[u8]]) -> u32 {
    let mut h: u32 = 0x811c_9dc5;
    for part in parts {
        for &b in *part {
            h ^= u32::from(b);
            h = h.wrapping_mul(0x0100_0193);
        }
    }
    h
}

/// картинка живого экрана (TUI): схема rasterизуется на суб-сетке клетки,
/// знаки текста остаются знаками, остальные клетки — заполнители. `cell` —
/// размер клетки в пикселях, его отчечивает терминал
pub fn placeholders(
    src: &str,
    width: usize,
    cell: (u16, u16),
    bg: (u8, u8, u8),
) -> Option<PlaceholderPicture> {
    // нулевая клетка — деление на ноль в раскладке и передаче: отчечивать
    // пиксели на клетку терминал не умеет, рисунка из этого не выйдет
    if cell.0 == 0 || cell.1 == 0 {
        return None;
    }
    let inks = Inks::new(bg);
    // идентификатор из исходника, ширины канвы и размера клетки: схема с тем
    // же текстом — та же картинка, но та же схема на другой ширине — другая
    // (раскладка иная, и передача под тем же id подменила бы первую);
    // 24 бита — под truecolor-цвет клетки
    match laid_out(src, width, Kind::Placeholders(&inks, cell)) {
        Some(layout::Output::Placeholders {
            cells,
            cols,
            px_w,
            px_h,
            rgba,
        }) => {
            let id = (fnv1a(&[
                src.as_bytes(),
                &width.to_le_bytes(),
                &cell.0.to_le_bytes(),
                &cell.1.to_le_bytes(),
            ]) % 0xff_ffff)
                + 1;
            let (cw, ch) = (usize::from(cell.0), usize::from(cell.1));
            let (gcols, grows) = (px_w / cw, px_h / ch);
            // пиксели сжаты (`o=z` — zlib-поток энкодера `deflate`): сырой
            // RGBA — мегабайты base64 на схему на каждый кадр правки
            let payload = crate::png::base64(&crate::deflate::zlib(&rgba));
            let mut tx = String::with_capacity(payload.len() + 128);
            crate::render_terminal::chunked(
                &mut tx,
                format!(
                    "\x1b_Ga=T,U=1,C=1,i={id},c={gcols},r={grows},f=32,s={px_w},v={px_h},o=z,q=2,"
                ),
                &payload,
            );
            Some(PlaceholderPicture {
                cols,
                id,
                rows: cells,
                tx,
            })
        }
        _ => None,
    }
}

/// Нарисовать диаграмму по исходнику не шире `width` клеток.
/// `None` — показать исходник.
pub fn display(src: &str, width: usize) -> Option<Picture> {
    match laid_out(src, width, Kind::Lines) {
        Some(layout::Output::Rows(rows)) => Some(rows),
        _ => None,
    }
}

/// То же точками: схема rasterизуется на точечной суб-сетке терминала
/// (2×4 точки в клетке, знаки Брайля) непрерывными линиями, без подложек.
/// `bg` — фон терминала: с ним выбирается цвет линий
pub fn paint(src: &str, width: usize, bg: (u8, u8, u8)) -> Option<Picture> {
    let inks = Inks::new(bg);
    match laid_out(src, width, Kind::Dots(&inks)) {
        Some(layout::Output::Rows(rows)) => Some(rows),
        _ => None,
    }
}

/// нарисованная картинка: пиксели суб-сеткeros клетки (RGBA, фон прозрачен)
/// и строки текста поверх. Картинка накрывает всю канву `cols × rows`
pub struct PixelImage {
    /// клеток канвы
    pub cols: usize,
    /// ширина и высота картинки в пикселях
    pub px_w: usize,
    pub px_h: usize,
    /// смещение содержимого от клетки курсора (в пикселях)
    pub dx: usize,
    pub dy: usize,
    pub rgba: Vec<u8>,
    pub rows: Picture,
}

/// То же суб-пикселями: геометрия rasterизуется в физические пиксели клетки
/// со сглаживанием — непрерывные линии любых кривизн, ни одной подложки.
/// `cell` — размер клетки в пикселях, его отчечивает терминал
pub fn image(src: &str, width: usize, cell: (u16, u16), bg: (u8, u8, u8)) -> Option<PixelImage> {
    // нулевая клетка — деление на ноль при rasterизации: None, не паника
    if cell.0 == 0 || cell.1 == 0 {
        return None;
    }
    let inks = Inks::new(bg);
    match laid_out(src, width, Kind::Image(&inks, cell)) {
        Some(layout::Output::Image {
            rgba,
            cols,
            px_w,
            px_h,
            dx,
            dy,
            rows,
        }) => Some(PixelImage {
            cols,
            px_w,
            px_h,
            dx,
            dy,
            rgba,
            rows,
        }),
        _ => None,
    }
}

/// какой поверхностью рисовать
#[derive(Clone, Copy)]
enum Kind<'a> {
    Lines,
    Dots(&'a Inks),
    Image(&'a Inks, (u16, u16)),
    Placeholders(&'a Inks, (u16, u16)),
}

/// поверхность рисования: общая для всех типов диаграмм
fn look_of(kind: Kind<'_>) -> layout::Look<'_> {
    match kind {
        Kind::Lines => layout::Look::Lines,
        Kind::Dots(i) => layout::Look::Dots(i),
        Kind::Image(i, cell) => layout::Look::Image(i, cell),
        Kind::Placeholders(i, cell) => layout::Look::Placeholders(i, cell),
    }
}

/// тип диаграммы: семейство графов (общая sugiyama-раскладка) или
/// семейства со своей раскладкой — последовательность, дерево, лента,
/// ветки git, ось времени, путь пользователя
enum Diagram {
    Graph(flow::Flow),
    Sequence(seq::Diagram),
    Mindmap(mindmap::Diagram),
    Git(gitgraph::Diagram),
    Timeline(timeline::Diagram),
    Journey(journey::Diagram),
    Gantt(gantt::Diagram),
    Kanban(kanban::Diagram),
    Packet(packet::Diagram),
    Quadrant(quadrant::Diagram),
    Pie(pie::Diagram),
    Xychart(xychart::Diagram),
    Sankey(sankey::Diagram),
    Radar(radar::Diagram),
    Info(info::Diagram),
    Requirement(super::mermaid::flow::Flow),
}

/// тип по первому ключевому слову исходника: комментарии и директивы `%%`
/// до него пропущены; незнакомое слово — исходник
fn detect(src: &str) -> Option<Diagram> {
    let mut chars = src.chars().peekable();
    loop {
        match chars.peek().copied() {
            Some(c) if c.is_whitespace() => {
                chars.next();
            }
            Some('%') => {
                chars.find(|&c| c == '\n');
            }
            _ => break,
        }
    }
    let kw: String = chars
        .take_while(|&c| c.is_alphanumeric() || c == '_' || c == '-')
        .collect();
    match kw.to_lowercase().as_str() {
        "flowchart" | "graph" => flow::parse(src).map(Diagram::Graph),
        "statediagram" | "statediagram-v2" => state::parse(src).map(Diagram::Graph),
        "erdiagram" => er::parse(src).map(Diagram::Graph),
        "classdiagram" => class::parse(src).map(Diagram::Graph),
        "sequencediagram" => seq::parse(src).map(Diagram::Sequence),
        "mindmap" => mindmap::parse(src).map(Diagram::Mindmap),
        "gitgraph" => gitgraph::parse(src).map(Diagram::Git),
        "timeline" => timeline::parse(src).map(Diagram::Timeline),
        "journey" => journey::parse(src).map(Diagram::Journey),
        "gantt" => gantt::parse(src).map(Diagram::Gantt),
        "kanban" => kanban::parse(src).map(Diagram::Kanban),
        "packet" | "packet-beta" => packet::parse(src).map(Diagram::Packet),
        "quadrantchart" => quadrant::parse(src).map(Diagram::Quadrant),
        "pie" => pie::parse(src).map(Diagram::Pie),
        "xychart" | "xychart-beta" => xychart::parse(src).map(Diagram::Xychart),
        "sankey" => sankey::parse(src).map(Diagram::Sankey),
        "radar-beta" => radar::parse(src).map(Diagram::Radar),
        "requirementdiagram" => requirement::parse(src).map(Diagram::Requirement),
        "block" | "block-beta" => block::parse(src).map(Diagram::Graph),
        "architecture-beta" => architecture::parse(src).map(Diagram::Graph),
        "info" => info::parse(src).map(Diagram::Info),
        "zenuml" => zenuml::parse(src).map(Diagram::Sequence),
        "c4context" | "c4container" | "c4component" | "c4dynamic" | "c4deployment" | "c4static" => {
            c4::parse(src).map(Diagram::Graph)
        }
        _ => None,
    }
}

fn laid_out(src: &str, width: usize, kind: Kind<'_>) -> Option<layout::Output> {
    let look = look_of(kind);
    let roomy = !matches!(kind, Kind::Lines);
    match detect(src)? {
        Diagram::Graph(flow) => {
            // не влезла — повернуть: широкая сверху вниз часто узкая слева направо
            layout::draw(&flow, flow.dir, width, look, roomy)
                .or_else(|| layout::draw(&flow, flow.dir.turned(), width, look, roomy))
        }
        Diagram::Sequence(d) => seq::draw(&d, width, look, roomy),
        Diagram::Mindmap(d) => mindmap::draw(&d, width, look, roomy),
        Diagram::Git(d) => gitgraph::draw(&d, width, look, roomy),
        Diagram::Timeline(d) => timeline::draw(&d, width, look),
        Diagram::Journey(d) => journey::draw(&d, width, look, roomy),
        Diagram::Gantt(d) => gantt::draw(&d, width, look),
        Diagram::Kanban(d) => kanban::draw(&d, width, look),
        Diagram::Packet(d) => packet::draw(&d, width, look),
        Diagram::Quadrant(d) => quadrant::draw(&d, width, look),
        Diagram::Pie(d) => pie::draw(&d, width, look),
        Diagram::Xychart(d) => xychart::draw(&d, width, look),
        Diagram::Sankey(d) => sankey::draw(&d, width, look),
        Diagram::Radar(d) => radar::draw(&d, width, look),
        Diagram::Info(d) => info::draw(&d, width, look),
        Diagram::Requirement(flow) => layout::draw(&flow, flow.dir, width, look, roomy),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// строки без стилей — так их видит терминал
    fn flat(rows: &Picture) -> Vec<String> {
        rows.iter()
            .map(|r| r.iter().map(|(_, t)| t.as_str()).collect())
            .collect()
    }

    fn lines(src: &str) -> Vec<String> {
        flat(&display(src, usize::MAX / 4).expect("схема нарисована"))
    }

    const APPROVED: &str = concat!(
        "flowchart TD\n",
        "    S([Start]) --> C{OK?}\n",
        "    C -->|yes| P[Process]\n",
        "    C -->|no| E([Error])\n",
        "    P --> D[(Store)]\n",
    );

    #[test]
    fn approved_picture() {
        assert_eq!(
            lines(APPROVED),
            [
                "         ╭─────╮",
                "        ( Start )",
                "         ╰──┬──╯",
                "            │",
                "            │",
                "        ╱───▼───╲",
                "       ╱         ╲",
                "       <   OK?   >",
                "       ╲         ╱",
                "        ╲┬─────┬╱",
                "         │ yes │ no",
                "         │     ╰───╮",
                "         │         │",
                "┌────────▼┐     ╭──▼──╮",
                "│ Process │    ( Error )",
                "└────┬────┘     ╰─────╯",
                "     │",
                "     │",
                "  ╭──▼──╮",
                " ╭┘     └╮",
                " │ Store │",
                " ╰┐     ┌╯",
                "  ╰─────╯"
            ]
        );
    }

    #[test]
    fn mirror_directions() {
        // снизу вверх: наконечник на нижней стороне цели, поток идёт вверх
        assert_eq!(
            lines("flowchart BT\n  A[Alpha] --> B[Beta]\n"),
            [
                "┌───────┐",
                "│ Beta  │",
                "└───▲───┘",
                "    │",
                "    │",
                "┌───┴───┐",
                "│ Alpha │",
                "└───────┘"
            ]
        );
        // справа налево: источник справа
        assert_eq!(
            lines("flowchart RL\n  A[Alpha] --> B[Beta]\n"),
            [
                "┌───────┐    ┌───────┐",
                "│ Beta  ◄────┤ Alpha │",
                "└───────┘    └───────┘"
            ]
        );
    }

    #[test]
    fn shapes() {
        assert_eq!(
            lines(concat!(
                "graph TD\n",
                "  a[Rect] --> b(Rounded)\n",
                "  b --> c([Stadium])\n",
                "  c --> d[[Subroutine]]\n",
                "  d --> e[(Cylinder)]\n",
                "  e --> f((Go))\n",
                "  f --> g{Decision?}\n",
                "  g --> h{{Hexagon}}\n",
                "  h --> i((Circle with long text))\n",
                "  i --> j[Two<br/>lines]\n",
            )),
            [
                "        ┌───────┐",
                "        │ Rect  │",
                "        └───┬───┘",
                "            │",
                "            │",
                "       ╭────▼────╮",
                "       │ Rounded │",
                "       ╰────┬────╯",
                "            │",
                "            │",
                "        ╭───▼───╮",
                "       ( Stadium )",
                "        ╰───┬───╯",
                "            │",
                "            │",
                "    ┌───────▼───────┐",
                "    ││ Subroutine  ││",
                "    └───────┬───────┘",
                "            │",
                "            │",
                "       ╭────▼────╮",
                "      ╭┘         └╮",
                "      │ Cylinder  │",
                "      ╰┐         ┌╯",
                "       ╰────┬────╯",
                "            │",
                "            │",
                "          ╭─▼─╮",
                "         ( Go  )",
                "          ╰─┬─╯",
                "            │",
                "            │",
                "       ╱────▼────╲",
                "      ╱           ╲",
                "      < Decision? >",
                "      ╲           ╱",
                "       ╲────┬────╱",
                "            │",
                "            │",
                "       ╱────▼────╲",
                "      │  Hexagon  │",
                "       ╲────┬────╱",
                "            │",
                "            │",
                "╭───────────▼───────────╮",
                "│ Circle with long text │",
                "╰───────────┬───────────╯",
                "            │",
                "            │",
                "        ┌───▼───┐",
                "        │  Two  │",
                "        │ lines │",
                "        └───────┘"
            ]
        );
    }

    #[test]
    fn tips_and_strokes() {
        assert_eq!(
            lines(concat!(
                "graph LR\n",
                "  A --o B\n  B --x C\n  C <--> D\n  D o--o E\n  E x--x F\n",
                "  F --- G\n  G -.- H\n  H === I\n",
            )),
            [
                "┌───┐    ┌───┐    ┌───┐    ┌───┐    ┌───┐    ┌───┐    ┌───┐    ┌───┐    ┌───┐",
                "│ A ├────○ B ├────x C ◄────► D ○────○ E x────x F ├────┤ G ├╌╌╌╌┤ H ╠════╣ I │",
                "└───┘    └───┘    └───┘    └───┘    └───┘    └───┘    └───┘    └───┘    └───┘"
            ]
        );
    }

    #[test]
    fn lines_carry_styles() {
        // рамка — приглушённая, подпись узла — обычная, подпись ребра — курсив
        let pic = display("graph TD\n  A[Start] -->|go| B\n", 80).unwrap();
        let styles: Vec<Style> = pic.iter().flatten().map(|(s, _)| *s).collect();
        assert!(styles.contains(&Style::border()));
        assert!(styles.contains(&Style::default().with_italic()));
        assert!(styles.contains(&Style::default()));
        // ширина каждой строки — сумма ширин отрезков
        for line in &pic {
            let text: String = line.iter().map(|(_, t)| t.as_str()).collect();
            assert_eq!(
                crate::width::str_width(&text),
                line.iter()
                    .map(|(_, t)| crate::width::str_width(t))
                    .sum::<usize>()
            );
        }
    }

    #[test]
    fn too_wide_turns_then_gives_up() {
        let src = "graph LR\n  A[Alpha] --> B[Beta]\n";
        // 22 клетки слева направо не влезли в 12 — схема повёрнута (9 клеток)
        let turned = display(src, 12).unwrap();
        assert_eq!(
            flat(&turned),
            [
                "┌───────┐",
                "│ Alpha │",
                "└───┬───┘",
                "    │",
                "    │",
                "┌───▼───┐",
                "│ Beta  │",
                "└───────┘"
            ]
        );
        assert!(display(src, 8).is_none());
        assert_eq!(display(src, 9).map(|p| flat(&p).len()), Some(8));
    }

    /// диаграмма состояний рисуется движком блок-схем: точки, ромб,
    /// композит рамкой; исходника в выводе нет
    #[test]
    fn state_diagram_is_drawn() {
        let src = concat!(
            "stateDiagram-v2\n",
            "  [*] --> Still\n",
            "  Still --> Moving : start\n",
            "  Moving --> Crash : hit\n",
            "  Crash --> [*]\n",
            "  state Active {\n",
            "    [*] --> Idle\n",
            "  }\n",
            "  state check <<choice>>\n",
            "  Still --> check\n",
            "  check --> Active\n",
        );
        let rows = lines(src);
        let text = rows.join("\n");
        for label in ["●", "Still", "Moving", "start", "Active", "Idle", "check"] {
            assert!(text.contains(label), "{label}:\n{text}");
        }
        // картинка, а не исходник
        assert!(!text.contains("-->"), "{text}");
        assert!(!text.contains("stateDiagram"));
    }

    /// последовательность: участники с линиями жизни, стрелки, заметка,
    /// рамка loop; активация открывается и закрывается
    #[test]
    fn sequence_diagram_is_drawn() {
        let src = concat!(
            "sequenceDiagram\n",
            "  participant A as Алиса\n",
            "  participant B as Боб\n",
            "  A->>+B: Привет\n",
            "  B-->>-A: Привет!\n",
            "  Note over A,B: встреча\n",
            "  loop пока не устали\n",
            "    A->>B: ещё\n",
            "  end\n",
        );
        let rows = lines(src);
        let text = rows.join("\n");
        for label in [
            "Алиса",
            "Боб",
            "Привет",
            "Привет!",
            "встреча",
            "пока не устали",
            "ещё",
        ] {
            assert!(text.contains(label), "{label}:\n{text}");
        }
        // картинка, а не исходник
        assert!(!text.contains("->>"), "{text}");
        assert!(!text.contains("sequenceDiagram"), "{text}");
        // участники повторяются вверху и внизу
        let first = rows.iter().take(3).count();
        assert!(first >= 3, "{text}");
        assert!(text.matches("Алиса").count() >= 2, "{text}");
        // рамка loop замкнута: у неё есть верхняя и нижняя границы
        assert!(text.contains('┌') && text.contains('└'), "{text}");
    }

    /// новые типы на всех поверхностях: точки, картинка, живой экран
    #[test]
    fn sequence_and_state_on_all_surfaces() {
        let seq = "sequenceDiagram\n  A->>+B: привет\n  B-->>-A: ответ\n";
        assert!(paint(seq, 60, (24, 24, 24)).is_some(), "точки");
        let img = image(seq, 60, (10, 20), (24, 24, 24)).expect("картинка");
        assert!(img.px_w > 0 && img.px_h > 0);
        let ph = placeholders(seq, 60, (10, 20), (24, 24, 24)).expect("живой экран");
        assert!(ph.rows.iter().flatten().any(|c| matches!(c, Pc::Ph { .. })));
        let st = "stateDiagram-v2\n  [*] --> Still\n  Still --> [*]\n";
        assert!(paint(st, 60, (24, 24, 24)).is_some(), "точки");
        assert!(image(st, 60, (10, 20), (24, 24, 24)).is_some(), "картинка");
        let ph = placeholders(st, 60, (10, 20), (24, 24, 24)).expect("живой экран");
        assert!(ph.rows.iter().flatten().any(|c| matches!(c, Pc::Ph { .. })));
    }

    /// наконечники класс-диаграмм в цвете — геометрией: у залитого ромба
    /// композиции плотная заливка, у контурного и треугольника — свои
    /// точки; у знакового пути — глифы (G06)
    #[test]
    fn class_tips_geometry_on_dots() {
        let tips = "classDiagram\n  Wheel --* Car\n  Car *-- Engine\n  Truck --|> Car\n";
        let dots = paint(tips, 90, (24, 24, 24)).expect("точки");
        let text: String = dots
            .iter()
            .map(|r| r.iter().map(|(_, t)| t.as_str()).collect::<String>())
            .collect();
        assert!(
            text.chars().any(|ch| "⣾⣷⣿⡿".contains(ch)),
            "заливка ромба композиции: {text}"
        );
        // без наконечников той плотности нет
        let plain = paint("classDiagram\n  Wheel -- Car\n", 90, (24, 24, 24)).expect("точки");
        let bare: String = plain
            .iter()
            .map(|r| r.iter().map(|(_, t)| t.as_str()).collect::<String>())
            .collect();
        assert!(
            !bare.chars().any(|ch| "⣾⣷⣿⡿".contains(ch)),
            "простая связь без заливки: {bare}"
        );
        // знаковый путь: глифы ромба и треугольника на месте
        let signs = lines(tips).join("\n");
        assert!(signs.contains('◆'), "ромб у знаков: {signs}");
        assert!(signs.contains('△'), "треугольник у знаков: {signs}");
    }

    /// ER: сущности с атрибутами, кардинальности текстом у концов,
    /// не отождествляющая связь пунктиром
    #[test]
    fn er_diagram_is_drawn() {
        let src = concat!(
            "erDiagram\n",
            "  CUSTOMER ||--o{ ORDER : places\n",
            "  CUSTOMER {\n",
            "    string name PK\n",
            "  }\n",
            "  PERSON }|..|{ CAR : driver\n",
        );
        let rows = lines(src);
        let text = rows.join("\n");
        for label in [
            "CUSTOMER",
            "ORDER",
            "string name (PK)",
            "places",
            "driver",
            "1",
            "0..*",
            "1..*",
        ] {
            assert!(text.contains(label), "{label}:\n{text}");
        }
        // картинка, а не исходник
        assert!(!text.contains("||--"), "{text}");
        assert!(!text.contains("erDiagram"), "{text}");
    }

    /// классы: наследование треугольником у родителя, композиция ромбом,
    /// члены в подписи, аннотация первой строкой
    #[test]
    fn class_diagram_is_drawn() {
        let src = concat!(
            "classDiagram\n",
            "  class Shape <<abstract>>\n",
            "  class BankAccount{\n",
            "    +String owner\n",
            "    +deposit(amount) bool\n",
            "  }\n",
            "  Shape <|-- Square\n",
            "  Square *-- BankAccount : держит\n",
            "  Customer \"1\" --> \"*\" BankAccount : owns\n",
        );
        let rows = lines(src);
        let text = rows.join("\n");
        for label in [
            "Customer",
            "Shape",
            "<<abstract>>",
            "BankAccount",
            "+String owner",
            "+deposit(amount) bool",
            "Square",
            "держит",
            "owns",
            "△",
            "◆",
        ] {
            assert!(text.contains(label), "{label}:\n{text}");
        }
        // картинка, а не исходник
        assert!(!text.contains("<|--"), "{text}");
        assert!(!text.contains("classDiagram"), "{text}");
    }

    /// mindmap: дерево-список с направляющими и обрамлением фигур
    #[test]
    fn mindmap_is_drawn() {
        let rows = lines("mindmap\n  root((мир))\n    Европа\n      Франция\n    Азия\n");
        let text = rows.join("\n");
        for label in ["((мир))", "Европа", "Франция", "Азия", "├─", "└─"]
        {
            assert!(text.contains(label), "{label}: {text}");
        }
        assert!(!text.contains("mindmap"), "{text}");
    }

    /// gitGraph: полосы веток с именами, кружки коммитов, подписи
    #[test]
    fn gitgraph_is_drawn() {
        let rows = lines(
            "gitGraph\n  commit id: \"A\"\n  branch dev\n  checkout dev\n  commit\n  checkout main\n  merge dev\n",
        );
        let text = rows.join("\n");
        for label in ["main", "dev", "A", "●"] {
            assert!(text.contains(label), "{label}: {text}");
        }
        assert!(!text.contains("gitGraph"), "{text}");
        assert!(!text.contains("commit"), "{text}");
    }

    /// timeline: периоды у оси, события справа, секция жирным
    #[test]
    fn timeline_is_drawn() {
        let rows = lines(
            "timeline\n  title История\n  2002 : LinkedIn\n  section Сейчас\n  2020 : Роботы\n",
        );
        let text = rows.join("\n");
        for label in [
            "История",
            "2002",
            "LinkedIn",
            "Сейчас",
            "2020",
            "Роботы",
            "●",
        ] {
            assert!(text.contains(label), "{label}: {text}");
        }
        assert!(!text.contains("timeline"), "{text}");
    }

    /// journey: оценка точками, участники в скобках
    #[test]
    fn journey_is_drawn() {
        let rows = lines(
            "journey\n  title Мой день\n  section Утро\n  Чай: 5: Я\n  Работать: 1: Я, Кот\n",
        );
        let text = rows.join("\n");
        for label in [
            "Мой день",
            "Утро",
            "Чай",
            "●●●●●",
            "●○○○○",
            "Работать",
            "Я, Кот",
        ] {
            assert!(text.contains(label), "{label}: {text}");
        }
        assert!(!text.contains("journey"), "{text}");
    }

    /// gantt: полосы задач на шкале, метки, ось дат
    #[test]
    fn gantt_is_drawn() {
        let rows = lines(
            "gantt\n  dateFormat YYYY-MM-DD\n  title План\n  section Работа\n  Задача A :a1, 2024-01-01, 10d\n  Задача B :done, after a1, 2d\n  Точка :milestone, m1, 2024-01-20, 0d\n",
        );
        let text = rows.join("\n");
        for label in [
            "План",
            "Работа",
            "Задача A",
            "Задача B",
            "Точка",
            "█",
            "▒",
            "◆",
            "2024-01-01",
        ] {
            assert!(text.contains(label), "{label}: {text}");
        }
        assert!(!text.contains("gantt"), "{text}");
    }

    /// kanban: колонки жирным, карточки списком, приоритет
    #[test]
    fn kanban_is_drawn() {
        let rows = lines(
            "kanban\n  todo[Todo]\n      id1[Написать доку]@{ priority: 'High', assigned: 'кто-то' }\n  done[Done]\n      id2[Фикс]\n",
        );
        let text = rows.join("\n");
        for label in ["Todo", "Написать доку", "High", "Done", "Фикс"] {
            assert!(text.contains(label), "{label}: {text}");
        }
        assert!(!text.contains("kanban"), "{text}");
    }

    /// packet: разрядные ряды с подписями полей
    #[test]
    fn packet_is_drawn() {
        let rows = lines(
            "packet\n  0-15: \"Source Port\"\n  16-31: \"Destination Port\"\n  32-39: \"Type\"\n",
        );
        let text = rows.join("\n");
        for label in ["Source Port", "Type", "┌", "┴"] {
            assert!(text.contains(label), "{label}: {text}");
        }
        assert!(!text.contains("packet"), "{text}");
    }

    /// quadrant: поле с осями, квадранты, точки на своих четвертях
    #[test]
    fn quadrant_is_drawn() {
        let rows = lines(
            "quadrantChart\n  title Кампании\n  x-axis Охват низ --> Охват высок\n  y-axis Низ --> Верх\n  quadrant-1 Развить\n  ВерхЛево: [0.1, 0.9]\n  НизПраво: [0.9, 0.1]\n",
        );
        let text = rows.join("\n");
        for label in [
            "Кампании",
            "Развить",
            "Охват низ",
            "ВерхЛево",
            "НизПраво",
            "●",
        ] {
            assert!(text.contains(label), "{label}: {text}");
        }
        assert!(!text.contains("quadrantChart"), "{text}");
    }

    /// последовательность шире панели — исходник, а не обрезанная картинка
    #[test]
    fn sequence_too_wide_is_source() {
        let src = concat!(
            "sequenceDiagram\n",
            "  participant A as УчастникСОченьДлиннымИменем\n",
            "  participant B as ВторойУчастникСДлиннымИменем\n",
            "  participant C as ТретийУчастникСДлиннымИменем\n",
            "  A->>B: длинное-предлинное сообщение через всю панель\n",
            "  B->>C: и ещё одно длинное сообщение для третьего\n",
            "  C->>A: и замыкающее длинное сообщение обратно\n",
        );
        assert!(display(src, 40).is_none(), "не влезла — исходник");
    }

    #[test]
    fn source_when_not_drawn() {
        // другой тип, сломанный исходник, пустая схема, вложенные подграфы
        for src in [
            "pie title x\n  \"a\": 1\n",
            "gantt\n  title План\n",
            "erDiagram\n  A {\n    string x\n",
            "erDiagram\n  A -- B\n",
            "classDiagram\n  class A {\n    +int x\n",
            "classDiagram\n  class A~T\n",
            "graph TD\n  A[Start\n",
            "graph TD\n  A --> A\n",
            "graph TD\n",
            "graph TD\n  subgraph a\n  subgraph b\n  A\n  end\n  end\n",
        ] {
            assert!(display(src, 200).is_none(), "{src}");
        }
    }

    #[test]
    fn cycles_subgraphs_and_long_edges() {
        // то, что чаще всего ломает раскладку: циклы, подграфы, рёбра через слой
        for src in [
            "flowchart TD\n  A --> B --> C --> D\n  C -.-> B\n  D --> A\n",
            "flowchart TB\n  c1-->a2\n  subgraph one\n  a1-->a2\n  end\n  subgraph two\n  b1-->b2\n  end\n  subgraph three\n  c1-->c2\n  end\n",
            "flowchart TD\n  A --> E\n  A --> B\n  B --> E\n  A --> C\n  C --> D\n  D ==> E\n",
            "graph LR\n  A[Start] --> B{Ready?}\n  B -- yes --> C[Go]\n  B -- no --> A\n",
        ] {
            let pic = display(src, 120).expect(src);
            for line in flat(&pic) {
                assert!(line.chars().count() <= 120, "{src}\n{line}");
            }
        }
    }

    #[test]
    fn signs_on_the_sides_are_kept() {
        // наконечник стоит рядом со скобкой и носиком, линия выходит из скобки
        assert_eq!(
            lines(concat!(
                "graph LR\n",
                "  A[Alpha] --> S([Stadium]) --> D[[Subroutine]] --> C{Choice?} --> O((OK)) --> B[Beta]\n",
            )),
            [
                "                                                     ╱───────╲",
                "┌───────┐      ╭───────╮      ┌───────────────┐     ╱         ╲      ╭───╮     ┌───────┐",
                "│ Alpha ├────►( Stadium )────►││ Subroutine  │├────►< Choice? >────►( OK  )────► Beta  │",
                "└───────┘      ╰───────╯      └───────────────┘     ╲         ╱      ╰───╯     └───────┘",
                "                                                     ╲───────╱"
            ]
        );
        // то же справа налево
        assert_eq!(
            lines(concat!(
                "graph RL\n",
                "  A[Alpha] --> S([Stadium]) --> D[[Subroutine]] --> B[Beta]\n",
            )),
            [
                "┌───────┐    ┌───────────────┐      ╭───────╮      ┌───────┐",
                "│ Beta  ◄────┤│ Subroutine  ││◄────( Stadium )◄────┤ Alpha │",
                "└───────┘    └───────────────┘      ╰───────╯      └───────┘"
            ]
        );
        // без наконечника линия заходит под знак
        assert_eq!(
            lines(concat!(
                "graph LR\n",
                "  A --- S([Stadium]) --- D[[Subroutine]] <--> G{Go?}\n",
            )),
            [
                "                                                ╱───╲",
                "┌───┐     ╭───────╮     ┌───────────────┐      ╱     ╲",
                "│ A ├────( Stadium )────┤│ Subroutine  ││◄────►< Go? >",
                "└───┘     ╰───────╯     └───────────────┘      ╲     ╱",
                "                                                ╲───╱"
            ]
        );
    }

    #[test]
    fn cycle_comes_to_the_side() {
        // сбоку в стадион
        assert_eq!(
            lines(concat!(
                "flowchart TD\n",
                "  S([Stadium]) --> B\n",
                "  B --> C\n",
                "  C -->|back| S\n",
            )),
            [
                " ╭───────╮",
                "( Stadium )◄─╮",
                " ╰───┬───╯   │",
                "     │       │",
                "     │       │",
                "   ┌─▼─┐     │",
                "   │ B │     │ back",
                "   └─┬─┘     │",
                "     │       │",
                "     │       │",
                "   ┌─▼─┐     │",
                "   │ C ├─────╯",
                "   └───┘"
            ]
        );
        // сбоку в ромб
        assert_eq!(
            lines(concat!(
                "flowchart TD\n",
                "  G{Done?} --> B\n",
                "  B --> C\n",
                "  C -->|back| G\n",
            )),
            [
                " ╱─────╲",
                "╱       ╲",
                "< Done? >◄─╮",
                "╲       ╱  │",
                " ╲──┬──╱   │",
                "    │      │",
                "    │      │",
                "  ┌─▼─┐    │ back",
                "  │ B │    │",
                "  └─┬─┘    │",
                "    │      │",
                "    │      │",
                "  ┌─▼─┐    │",
                "  │ C ├────╯",
                "  └───┘"
            ]
        );
        // из ромба в узел
        assert_eq!(
            lines(concat!(
                "flowchart TD\n",
                "  B[Box] --> D{Done?}\n",
                "  D -->|again| B\n",
            )),
            [
                " ┌─────┐",
                " │ Box ◄───╮",
                " └──┬──┘   │",
                "    │      │",
                "    │      │ again",
                " ╱──▼──╲   │",
                "╱       ╲  │",
                "< Done? >──╯",
                "╲       ╱",
                " ╲─────╱"
            ]
        );
        // справа налево: два ребра сливаются в один наконечник
        assert_eq!(
            lines(concat!(
                "flowchart RL\n",
                "  B --> S([Stadium])\n",
                "  C --> S\n",
            )),
            [
                "                ┌───┐",
                "              ╭─┤ B │",
                "              │ └───┘",
                "              │",
                " ╭───────╮    │",
                "( Stadium )◄─┬╯",
                " ╰───────╯   │",
                "             │  ┌───┐",
                "             ╰──┤ C │",
                "                └───┘"
            ]
        );
    }

    #[test]
    fn several_lines_keep_the_sides() {
        assert_eq!(
            lines(concat!(
                "flowchart TD\n",
                "  G{First line<br>second line} --> H{{Hex<br>agon}}\n",
                "  H --> C[(Data<br>base)] --> K[[Sub<br>routine]]\n",
            )),
            [
                " ╱───────────╲",
                "╱             ╲",
                "< First line  >",
                "│ second line │",
                "╲             ╱",
                " ╲─────┬─────╱",
                "       │",
                "       │",
                "   ╱───▼───╲",
                "  │   Hex   │",
                "  │  agon   │",
                "   ╲───┬───╱",
                "       │",
                "       │",
                "    ╭──▼──╮",
                "   ╭┘     └╮",
                "   │ Data  │",
                "   │ base  │",
                "   ╰┐     ┌╯",
                "    ╰──┬──╯",
                "       │",
                "       │",
                " ┌─────▼─────┐",
                " ││   Sub   ││",
                " ││ routine ││",
                " └───────────┘"
            ]
        );
        // сбоку линия сливается с боковиной
        assert_eq!(
            lines(concat!(
                "flowchart LR\n",
                "  A --> G{First line<br>second line} --> H{{Hex<br>agon}}\n",
            )),
            [
                "           ╱───────────╲",
                "┌───┐     ╱             ╲     ╱───────╲",
                "│ A ├────►< First line  >────►   Hex   │",
                "└───┘     │ second line │    │  agon   │",
                "          ╲             ╱     ╲───────╱",
                "           ╲───────────╱"
            ]
        );
    }

    #[test]
    fn node_is_as_wide_as_its_ports() {
        assert_eq!(
            lines(concat!(
                "flowchart TD\n",
                "  A --> D\n",
                "  B --> D\n",
                "  C --> D\n",
                "  D --> E\n",
                "  D --> F\n",
                "  D --> G\n",
            )),
            [
                "┌───┐    ┌───┐    ┌───┐",
                "│ A │    │ B │    │ C │",
                "└─┬─┘    └─┬─┘    └─┬─┘",
                "  │        │        │",
                "  ╰──────╮ │ ╭──────╯",
                "         │ │ │",
                "        ┌▼─▼─▼┐",
                "        │  D  │",
                "        └┬─┬─┬┘",
                "         │ │ │",
                "  ╭──────╯ │ ╰──────╮",
                "  │        │        │",
                "┌─▼─┐    ┌─▼─┐    ┌─▼─┐",
                "│ E │    │ F │    │ G │",
                "└───┘    └───┘    └───┘"
            ]
        );
        // слева направо порта сбоку: узел выше
        assert_eq!(
            lines(concat!(
                "flowchart LR\n",
                "  A --> D\n",
                "  B --> D\n",
                "  C --> D\n",
            )),
            [
                "┌───┐",
                "│ A ├──╮",
                "└───┘  │",
                "       │",
                "       │",
                "       │ ┌───┐",
                "       ╰─►   │",
                "┌───┐    │   │",
                "│ B ├────► D │",
                "└───┘    │   │",
                "       ╭─►   │",
                "       │ └───┘",
                "       │",
                "       │",
                "┌───┐  │",
                "│ C ├──╯",
                "└───┘"
            ]
        );
    }

    #[test]
    fn edges_from_one_port_share_a_trunk() {
        assert_eq!(
            lines(concat!(
                "flowchart LR\n",
                "  A[Alpha] --> S([Stadium])\n",
                "  S --> B\n",
                "  S --> C\n",
            )),
            [
                "                             ┌───┐",
                "                           ╭─► B │",
                "                           │ └───┘",
                "                           │",
                "┌───────┐      ╭───────╮   │",
                "│ Alpha ├────►( Stadium )──┤",
                "└───────┘      ╰───────╯   │",
                "                           │ ┌───┐",
                "                           ╰─► C │",
                "                             └───┘"
            ]
        );
    }

    #[test]
    fn turns_nest_without_crossings() {
        assert_eq!(
            lines(concat!(
                "flowchart TD\n",
                "  A --> H{{Hexagon}}\n",
                "  H --> B\n",
                "  H --> C\n",
                "  H --> D\n",
                "  H --> E\n",
            )),
            [
                "              ┌───┐",
                "              │ A │",
                "              └─┬─┘",
                "                │",
                "                │",
                "           ╱────▼────╲",
                "          │  Hexagon  │",
                "           ╲─┬─┬─┬─┬─╱",
                "             │ │ │ │",
                "  ╭──────────╯ │ │ ╰─────────╮",
                "  │        ╭───╯ ╰──╮        │",
                "  │        │        │        │",
                "┌─▼─┐    ┌─▼─┐    ┌─▼─┐    ┌─▼─┐",
                "│ B │    │ C │    │ D │    │ E │",
                "└───┘    └───┘    └───┘    └───┘"
            ]
        );
    }

    #[test]
    fn merge_is_centred_between_its_sources() {
        assert_eq!(
            lines(concat!("flowchart TD\n", "  A --> C\n", "  B --> C\n",)),
            [
                "┌───┐    ┌───┐",
                "│ A │    │ B │",
                "└─┬─┘    └─┬─┘",
                "  │        │",
                "  ╰───╮ ╭──╯",
                "      │ │",
                "     ┌▼─▼┐",
                "     │ C │",
                "     └───┘"
            ]
        );
        // развилка и слияние
        assert_eq!(
            lines(concat!(
                "flowchart TD\n",
                "  S --> D{OK?}\n",
                "  D -->|yes| L[Left]\n",
                "  D -->|no| R[Right]\n",
                "  L --> F[Finish]\n",
                "  R --> F\n",
            )),
            [
                "         ┌───┐",
                "         │ S │",
                "         └─┬─┘",
                "           │",
                "           │",
                "       ╱───▼───╲",
                "      ╱         ╲",
                "      <   OK?   >",
                "      ╲         ╱",
                "       ╲┬─────┬╱",
                "    yes │     │ no",
                "    ╭───╯     │",
                "    │         │",
                "┌───▼───┐    ┌▼──────┐",
                "│ Left  │    │ Right │",
                "└───┬───┘    └───┬───┘",
                "    │            │",
                "    ╰─────╮ ╭────╯",
                "          │ │",
                "      ┌───▼─▼───┐",
                "      │ Finish  │",
                "      └─────────┘"
            ]
        );
    }

    #[test]
    fn parallel_loops_take_both_sides() {
        assert_eq!(
            lines(concat!(
                "flowchart TD\n",
                "  A --> B\n",
                "  B --> C\n",
                "  C --> A\n",
                "  B --> D\n",
                "  D --> B\n",
            )),
            [
                "       ┌───┐",
                "╭──────► A │",
                "│      └─┬─┘",
                "│        │",
                "│        │",
                "│      ┌─▼─┐",
                "│      │ B ◄──────╮",
                "│      └┬─┬┘      │",
                "│       │ │       │",
                "│   ╭───╯ ╰──╮    │",
                "│   │        │    │",
                "│ ┌─▼─┐    ┌─▼─┐  │",
                "╰─┤ C │    │ D ├──╯",
                "  └───┘    └───┘"
            ]
        );
        // подписи — снаружи полос
        assert_eq!(
            lines(concat!(
                "flowchart TD\n",
                "  A --> B\n",
                "  B -->|out| C\n",
                "  C -->|back to A| A\n",
                "  B --> D\n",
                "  D -->|retry| B\n",
            )),
            [
                "                  ┌───┐",
                "           ╭──────► A │",
                "           │      └─┬─┘",
                "           │        │",
                "           │        │",
                "           │   ┌────▼────┐",
                "back to A  │   │    B    ◄───╮",
                "           │   └──┬─────┬┘   │",
                "           │  out │     │    │",
                "           │   ╭──╯     │    │ retry",
                "           │   │        │    │",
                "           │ ┌─▼─┐    ┌─▼─┐  │",
                "           ╰─┤ C │    │ D ├──╯",
                "             └───┘    └───┘"
            ]
        );
        // слева направо: полоса сверху и снизу
        assert_eq!(
            lines(concat!(
                "flowchart LR\n",
                "  A --> B\n",
                "  B --> C\n",
                "  C --> A\n",
                "  B --> D\n",
                "  D --> B\n",
            )),
            [
                "  ╭─────────────────╮",
                "  │                 │",
                "  │               ┌─┴─┐",
                "  │             ╭─► C │",
                "  │             │ └───┘",
                "  │      ┌───┐  │",
                "┌─▼─┐    │   ├──╯",
                "│ A ├────► B │",
                "└───┘    │   ├──╮",
                "         └─▲─┘  │ ┌───┐",
                "           │    ╰─► D │",
                "           │      └─┬─┘",
                "           │        │",
                "           │        │",
                "           ╰────────╯"
            ]
        );
    }

    #[test]
    fn subgraph_frame_is_tight() {
        // заголовок строкой внутри: рамка невысокая
        assert_eq!(
            lines(concat!(
                "flowchart LR\n",
                "  subgraph g [Группа]\n",
                "  A --> B\n",
                "  end\n",
                "  B --> C\n",
            )),
            [
                "┌────────────────┐    ┌───┐",
                "│  Группа        │  ╭─► C │",
                "│ ┌───┐    ┌───┐ │  │ └───┘",
                "│ │ A ├────► B ├─┼──╯",
                "│ └───┘    └───┘ │",
                "└────────────────┘"
            ]
        );
        // полоса цикла — под рамкой, не на ней
        assert_eq!(
            lines(concat!(
                "flowchart LR\n",
                "  subgraph g [Группа]\n",
                "  A --> B\n",
                "  end\n",
                "  B --> C\n",
                "  C -->|again| A\n",
            )),
            [
                "┌────────────────┐    ┌───┐",
                "│  Группа        │  ╭─► C │",
                "│ ┌───┐    ┌───┐ │  │ └─┬─┘",
                "│ │ A ├────► B ├─┼──╯   │",
                "│ └─▲─┘    └───┘ │      │",
                "└───┼────────────┘      │",
                "    │                   │",
                "    │                   │",
                "    ╰───────────────────╯",
                "            again"
            ]
        );
    }

    #[test]
    fn lines_spread_under_labels() {
        // узел с подписями у линий шире: линии прямые, подписи — рядом, не друг на друге
        assert_eq!(
            lines(concat!(
                "flowchart TD\n",
                "  T[Test] -->|pass| D[Deploy]\n",
                "  D --> M[Monitor]\n",
                "  M --> F[Fix]\n",
                "  T -->|fail| F\n",
            )),
            [
                "┌─────────┐",
                "│  Test   │",
                "└┬───────┬┘",
                " │ fail  │ pass",
                " │       │",
                " │  ┌────▼────┐",
                " │  │ Deploy  │",
                " │  └────┬────┘",
                " │       │",
                " │       │",
                " │  ┌────▼────┐",
                " │  │ Monitor │",
                " │  └┬────────┘",
                " │   │",
                " │   │",
                "┌▼───▼────┐",
                "│   Fix   │",
                "└─────────┘",
            ]
        );
        // линия поворачивает налево у края рисунка — подпись слева от неё, рисунок сдвинут
        assert_eq!(
            lines(concat!(
                "flowchart TD\n",
                "  S[Start] --> X[Middle]\n",
                "  S -->|no| Y[No]\n",
                "  X --> Y\n",
            )),
            [
                " ┌───────┐",
                " │ Start │",
                " └─┬────┬┘",
                "no │    │",
                " ╭─╯    │",
                " │      │",
                " │  ┌───▼─────┐",
                " │  │ Middle  │",
                " │  └┬────────┘",
                " │   │",
                " ╰─╮ │",
                "   │ │",
                " ┌─▼─▼───┐",
                " │  No   │",
                " └───────┘",
            ]
        );
    }

    #[test]
    fn long_label_folds_under_the_node() {
        // три строки — одна под другой между узлами, не на рамке
        assert_eq!(
            lines(concat!(
                "flowchart TD\n",
                "  A[Start] -->|one two three four five six seven eight nine| B[End]\n",
            )),
            [
                "┌───────┐",
                "│ Start │",
                "└───┬───┘",
                "    │ one two three",
                "    │ four five six",
                "    │ seven eight nine",
                " ┌──▼──┐",
                " │ End │",
                " └─────┘"
            ]
        );
        // линия поворачивает — строки над углом поворота
        assert_eq!(
            lines(concat!(
                "flowchart TD\n",
                "  A[Start] -->|one two three four five six seven| B[End]\n",
                "  A -->|no| C[Other place]\n",
            )),
            [
                "  ┌─────────────────┐",
                "  │      Start      │",
                "  └┬───────────────┬┘",
                "   │ one two three │ no",
                "   │ four five six │",
                "   │ seven         │",
                "┌──▼──┐    ┌───────▼─────┐",
                "│ End │    │ Other place │",
                "└─────┘    └─────────────┘"
            ]
        );
    }

    #[test]
    fn long_label_folds_above_the_line() {
        // над первой линией ребра; узлы сдвинуты вниз, чтобы строки поместились
        assert_eq!(
            lines(concat!(
                "flowchart LR\n",
                "  A[Start] -->|one two three four five six seven eight nine| B[End]\n",
            )),
            [
                "           one two three",
                "           four five six",
                "┌───────┐  seven eight nine  ┌─────┐",
                "│ Start ├────────────────────► End │",
                "└───────┘                    └─────┘"
            ]
        );
        // две строки — одна под другой, с клеткой от узла и от поворота
        assert_eq!(
            lines(concat!(
                "flowchart LR\n",
                "  A[Start] -->|a pretty long label| B[End]\n",
                "  A --> C[End two]\n",
            )),
            [
                "                          ┌─────┐",
                "                        ╭─► End │",
                "          a pretty long │ └─────┘",
                "┌───────┐ label         │",
                "│       ├───────────────╯",
                "│ Start │",
                "│       ├───────────────╮",
                "└───────┘               │ ┌─────────┐",
                "                        ╰─► End two │",
                "                          └─────────┘"
            ]
        );
    }

    #[test]
    fn long_edge_runs_straight() {
        // до порта цели линия не доходит — ребро идёт по линии порта источника
        assert_eq!(
            lines(concat!(
                "flowchart TD\n",
                "  D{Logged in?} -->|No| T[Login page]\n",
                "  D -->|Yes| M[Dashboard]\n",
                "  M --> N[Logout]\n",
                "  N --> T\n",
            )),
            [
                " ╱───────────╲",
                "╱             ╲",
                "< Logged in?  >",
                "╲             ╱",
                " ╲┬────────┬─╱",
                "  │ No     │ Yes",
                "  │        │",
                "  │  ┌─────▼─────┐",
                "  │  │ Dashboard │",
                "  │  └─────┬─────┘",
                "  │        │",
                "  │        │",
                "  │   ┌────▼────┐",
                "  │   │ Logout  │",
                "  │   └┬────────┘",
                "  │    │",
                "  │    │",
                "┌─▼────▼──────┐",
                "│ Login page  │",
                "└─────────────┘"
            ]
        );
        // целиком ни на одну линию — прямой кусок между двумя изломами
        assert_eq!(
            lines(concat!(
                "flowchart TD\n",
                "  D{Choice} -->|no| T[Target]\n",
                "  D -->|yes| M[Middle one]\n",
                "  M --> N[Next one]\n",
                "  N --> T\n",
            )),
            [
                "  ╱───────╲",
                " ╱         ╲",
                " < Choice  >",
                " ╲         ╱",
                "  ╲┬─────┬╱",
                "no │     │ yes",
                " ╭─╯     │",
                " │       │",
                " │  ┌────▼────────┐",
                " │  │ Middle one  │",
                " │  └──────┬──────┘",
                " │         │",
                " │         │",
                " │   ┌─────▼─────┐",
                " │   │ Next one  │",
                " │   └─┬─────────┘",
                " │     │",
                " ╰───╮ │",
                "     │ │",
                "  ┌──▼─▼────┐",
                "  │ Target  │",
                "  └─────────┘"
            ]
        );
    }

    /// пиксельная картинка — та же раскладка: столько же строк и те же слова.
    /// Подписи узлов стоят на тех же строках (проверяет тест в `layout`),
    /// подписи косых линий ложатся у их середины — места другие, слова те же
    #[test]
    fn pixels_and_lines_say_the_same() {
        let flow = flow::parse(APPROVED).expect("схема разобрана");
        let lines = match layout::draw(&flow, flow.dir, usize::MAX / 4, layout::Look::Lines, true)
            .expect("схема нарисована")
        {
            layout::Output::Rows(rows) => flat(&rows),
            layout::Output::Image { .. } | layout::Output::Placeholders { .. } => unreachable!(),
        };
        let pixels = flat(&paint(APPROVED, usize::MAX / 4, (0, 0, 0)).expect("схема нарисована"));
        assert_eq!(pixels.len(), lines.len());
        let words = |rows: &[String]| {
            let mut w: Vec<String> = rows
                .iter()
                .flat_map(|r| {
                    r.split(|c: char| !c.is_alphanumeric())
                        .filter(|s| !s.is_empty())
                        .map(String::from)
                })
                .collect();
            w.sort();
            w
        };
        assert_eq!(words(&lines), words(&pixels));
    }

    /// картинка живого экрана: передача открывается виртуальным
    /// размещением, клетки без знаков — заполнители, канва непрозрачна
    #[test]
    fn placeholders_are_wired() {
        let src = "flowchart TD\n    A --> B\n";
        let pic = placeholders(src, 80, (10, 20), (24, 24, 24)).expect("нарисована");
        assert!(
            pic.tx.contains("\x1b_Ga=T,U=1,C=1,i="),
            "{:?}",
            pic.tx.chars().take(120).collect::<String>()
        );
        assert!(pic.tx.contains("f=32,s=") && pic.tx.contains("v="));
        assert!(pic.tx.contains(",c=") && pic.tx.contains(",r="));
        assert!(
            pic.tx.contains("q=2,m="),
            "{:?}",
            pic.tx.chars().take(140).collect::<String>()
        );
        // заполнители есть, знаки текста на месте
        assert!(pic
            .rows
            .iter()
            .flatten()
            .any(|c| matches!(c, Pc::Ph { .. })));
        let text: String = pic
            .rows
            .iter()
            .flatten()
            .filter_map(|c| match c {
                Pc::Sign(_, t) => Some(t.as_str()),
                _ => None,
            })
            .collect();
        assert!(text.contains("A") && text.contains("B"), "{text}");
        // идентификатор стабилен и не нулевой
        let again = placeholders(src, 80, (10, 20), (24, 24, 24)).expect("нарисована");
        assert_eq!(pic.id, again.id);
        assert!(pic.id > 0 && pic.id <= 0xff_ffff);
        // та же схема на другой ширине — другая картинка: раскладка иная,
        // и передача под тем же id подменила бы данные первой
        let narrower = placeholders(src, 40, (10, 20), (24, 24, 24)).expect("нарисована");
        assert_ne!(pic.id, narrower.id);
    }

    /// канва заполнителей непрозрачна: интерьер фигур залит фоном — kitty
    /// блендит пустые (прозрачные) клетки в сырые знаки
    #[test]
    fn placeholder_canvas_is_opaque() {
        let src = "flowchart TD\n    A --> B\n";
        let pic = placeholders(src, 80, (10, 20), (24, 24, 24)).expect("нарисована");
        assert!(
            pic.rows
                .iter()
                .any(|r| r.iter().any(|c| matches!(c, Pc::Ph { .. }))),
            "заполнителей нет"
        );
        // пиксели сжаты (`o=z`) — фон виден только внутри потока; саму
        // непрозрачность канвы в пикселях проверяет тест в `layout`
        assert!(pic.tx.contains("o=z"), "пиксели не сжаты");
        // обрезка — по содержимому и знакам, а не по всей канве панели:
        // распухшая передача на каждый кадр не доходит до терминала
        let sval: usize = pic
            .tx
            .split("s=")
            .nth(1)
            .and_then(|s| s.split(',').next())
            .and_then(|s| s.parse().ok())
            .expect("размер в передаче");
        assert!(sval < 400, "картинка {sval}px — шире содержимого");
    }

    /// размер из передачи: `ключ=число,`
    fn tx_num(tx: &str, key: &str) -> usize {
        tx.split(&format!("{key}="))
            .nth(1)
            .and_then(|s| s.split(',').next())
            .and_then(|s| s.parse().ok())
            .expect("поле передачи")
    }

    /// хвост широкого знака — не заполнитель и не пробел: клетка занята
    /// правой половиной глифа, любой знак там сдвигал бы хвост строки на
    /// клетку, а заполнитель нарисовал бы пиксели поверх подписи
    #[test]
    fn wide_sign_tail_prints_nothing() {
        let src = "flowchart LR\n    A[世界] --> B\n";
        let pic = placeholders(src, 60, (10, 20), (24, 24, 24)).expect("нарисована");
        let mut wide = 0usize;
        for row in &pic.rows {
            for pair in row.windows(2) {
                if let (Pc::Sign(_, t), tail) = (&pair[0], &pair[1]) {
                    if crate::width::str_width(t) > 1 {
                        wide += 1;
                        assert!(matches!(tail, Pc::Ghost), "хвост широкого знака — {tail:?}");
                    }
                }
            }
        }
        assert!(wide > 0, "широких знаков нет в клетках");
    }

    /// номера заполнителей обходят те, к которым терминал не приклеит
    /// диакритику: иначе строка выходит сырыми знаками, а колонка сдвигает
    /// хвост каждой строки на клетку (номера 31, 77, … в таблице kitty есть,
    /// но это буквы и пунктуация, а не Extend)
    #[test]
    fn placeholders_skip_unjoinable_numbers() {
        // схема шире и выше 31 клетки: номер 31 нужен и по колонке, и по ряду
        let src = concat!(
            "flowchart TD\n",
            "    A([Начало]) --> B{Есть контент?}\n",
            "    B -->|Да| C[Опубликовать пост]\n",
            "    B -->|Нет| D[Добавить описание и ссылки]\n",
            "    C --> E[Подождать 3–7 дней]\n",
            "    D --> E\n",
            "    E --> F[Проверить поиск в ВК]\n",
            "    F --> G{Находится?}\n",
        );
        let (cw, ch) = (14u16, 25u16);
        let pic = placeholders(src, 60, (cw, ch), (24, 24, 24)).expect("нарисована");
        let mut rows = std::collections::BTreeSet::new();
        let mut cols = std::collections::BTreeSet::new();
        for (y, row) in pic.rows.iter().enumerate() {
            for (x, c) in row.iter().enumerate() {
                if let Pc::Ph { img_row, img_col } = c {
                    assert!(
                        crate::render_terminal::diacritic_joins(*img_row),
                        "ряд {img_row} не приклеится (клетка {y}, {x})"
                    );
                    assert!(
                        crate::render_terminal::diacritic_joins(*img_col),
                        "колонка {img_col} не приклеится (клетка {y}, {x})"
                    );
                    rows.insert(*img_row);
                    cols.insert(*img_col);
                }
            }
        }
        // 31 и 77 не выданы никому, 32 выдан — номер пропущен полосой
        assert!(
            !rows.contains(&31) && !cols.contains(&31),
            "{rows:?} {cols:?}"
        );
        assert!(cols.contains(&32), "после пропуска нет 32: {cols:?}");
        assert!(rows.contains(&32), "после пропуска нет 32: {rows:?}");
        // сетка передачи — по последнему выданному номеру, и картинка ей
        // ровно соответствует: kitty вписывает картинку в рамку клеток с
        // сохранением пропорций, расхождение сдвинуло бы пиксели от знаков
        let grid = (tx_num(&pic.tx, "c"), tx_num(&pic.tx, "r"));
        assert_eq!(grid.0, *cols.iter().max().unwrap());
        assert_eq!(grid.1, *rows.iter().max().unwrap());
        assert_eq!(tx_num(&pic.tx, "s"), grid.0 * usize::from(cw));
        assert_eq!(tx_num(&pic.tx, "v"), grid.1 * usize::from(ch));
    }

    /// низ картинки — ряды контуров без знаков — не выпадает из потока
    /// текста: иначе следующий абзац ложится на рисунок
    #[test]
    fn image_text_reaches_the_image_bottom() {
        // цилиндр: нижний овал на строку-две ниже последней строки текста
        let src = "flowchart TD\n    A --> B[(База)]\n";
        let img = image(src, 80, (10, 20), (0, 0, 0)).expect("нарисована");
        // низ картинки — ряд контуров ниже последней строки текста; текст
        // добивается до него пустыми строками
        let bottom = (img.dy + img.px_h) / 20;
        assert_eq!(img.rows.len(), bottom);
        // добитые ряды пусты — это место контуров, не текста
        assert!(img.rows[bottom - 1].is_empty());
    }

    /// под заголовком подграфа пикселей рамки нет: рамка рвётся вокруг
    /// заголовка, как в безцветном виде
    #[test]
    fn title_wipes_the_frame_under_itself() {
        let src = "flowchart TB\n  c1 --> a2\n  subgraph one [Первый]\n  a1 --> a2\n  end\n";
        let img = image(src, 80, (10, 20), (0, 0, 0)).expect("нарисована");
        // находим строку и столбец заголовка
        let mut at = None;
        for (k, row) in img.rows.iter().enumerate() {
            let mut col = 0usize;
            for (_, t) in row {
                if t.contains("Перв") {
                    at = Some((k, col + t.find("Перв").unwrap()));
                }
                col += t.chars().count();
            }
        }
        let (row, col) = at.expect("заголовок найден");
        // в клетках заголовка пикселей быть не должно
        for cy in row * 20..(row + 1) * 20 {
            for cx in col * 10..(col + 6) * 10 {
                let a = img.rgba[(cy * img.px_w + cx) * 4 + 3];
                assert_eq!(a, 0, "пиксель под заголовком: ({cx}, {cy})");
            }
        }
    }

    /// низ многострочной подписи косой линии не заходит на цель
    #[test]
    fn skew_label_fits_between_shapes() {
        let src = "flowchart TD\n    A[Начало] -->|одно два три четыре пять шесть семь восемь| B[Конец]\n";
        let img = image(src, 80, (10, 20), (0, 0, 0)).expect("нарисована");
        let mut label_rows = Vec::new();
        let mut target_row = None;
        for (k, row) in img.rows.iter().enumerate() {
            let text: String = row.iter().map(|(_, t)| t.as_str()).collect();
            if text.contains("восемь") {
                label_rows.push(k);
            }
            if text.contains("Конец") {
                target_row = Some(k);
            }
        }
        let target = target_row.expect("цель найдена");
        for &r in &label_rows {
            assert!(r < target, "строка подписи {r} на цели {target}");
        }
        assert!(!label_rows.is_empty());
    }

    /// ни одной подложки: рисунок — точки Брайля цветом линий и знаки текста
    #[test]
    fn dots_carry_the_line_colour_and_no_background() {
        let rows = paint(APPROVED, usize::MAX / 4, (10, 20, 30)).expect("схема нарисована");
        let mut dotted = 0;
        for row in &rows {
            for (st, s) in row {
                assert!(st.bg.is_none(), "подложка: {st:?}");
                for c in s.chars() {
                    if ('\u{2800}'..='\u{28ff}').contains(&c) {
                        dotted += 1;
                        assert_eq!(
                            st.color,
                            Style::default().with_color(235, 235, 235).color,
                            "{st:?}"
                        );
                    }
                }
            }
        }
        assert!(dotted > 20);
    }
}
