//! Терминальный рендер (md2ansi): HTML парсера → события → блоки →
//! раскладка с переносом по ширине терминала → ANSI. Фаза 1 строит блоки,
//! фаза 2 рендерит с учётом профиля цвета, OSC 8 и ширины.

use crate::ansi::{osc8_open, sgr_open, Profile, Style, OSC8_CLOSE, RESET};
use crate::html_events::{tokenize, Ev, Tag};
use crate::width::str_width;

#[derive(Clone, Copy, PartialEq)]
enum Align {
    Left,
    Center,
    Right,
}

/// Параметры рендера.
#[derive(Clone, Copy)]
pub struct RenderOpts {
    pub profile: Profile,
    pub width: usize,
    pub wrap: bool,
    pub osc8: bool,
}

#[derive(Clone, Debug)]
struct Run {
    text: String,
    st: Style,
    link: Option<String>,
    /// жёсткий перенос (<br />)
    br: bool,
}

#[allow(dead_code)] // lang — задел под бейдж языка в блоке кода
enum Block {
    Head(u8, Vec<Run>),
    Para(Vec<Run>),
    Code {
        lang: Option<String>,
        text: String,
    },
    Quote(Vec<Block>),
    List {
        ordered: bool,
        start: u64,
        items: Vec<Vec<Block>>,
    },
    Table {
        aligns: Vec<Align>,
        head: Vec<Vec<Run>>,
        rows: Vec<Vec<Vec<Run>>>,
    },
    Rule,
}

/* ===== Фаза 1: события → блоки ===== */

enum Frame {
    Root(Vec<Block>),
    Quote(Vec<Block>),
    Li(Vec<Block>),
    List {
        ordered: bool,
        start: u64,
        items: Vec<Vec<Block>>,
    },
}

struct TableBuild {
    aligns: Vec<Align>,
    head: Vec<Vec<Run>>,
    rows: Vec<Vec<Vec<Run>>>,
    cur_row: Vec<Vec<Run>>,
    in_head: bool,
}

fn align_of(a: &Option<String>) -> Align {
    match a.as_deref() {
        Some("center") => Align::Center,
        Some("right") => Align::Right,
        _ => Align::Left,
    }
}

fn build_blocks(evs: &[Ev]) -> Vec<Block> {
    let mut stack: Vec<Frame> = vec![Frame::Root(Vec::new())];
    let mut pending: Vec<Run> = Vec::new();
    let mut style_stack: Vec<Style> = Vec::new();
    let mut link_stack: Vec<String> = Vec::new();
    let mut table: Option<TableBuild> = None;

    macro_rules! cur_runs {
        () => {{
            let mut st = Style::default();
            for s in &style_stack {
                st = merge_style(st, *s);
            }
            Run {
                text: String::new(),
                st,
                link: link_stack.last().cloned(),
                br: false,
            }
        }};
    }

    for ev in evs {
        match ev {
            Ev::Text(t) => {
                // whitespace-only текст на блочном уровне — разделитель блоков
                if pending.is_empty()
                    && style_stack.is_empty()
                    && link_stack.is_empty()
                    && t.bytes().all(|c| c == b'\n' || c == b' ' || c == b'\t')
                {
                    continue;
                }
                let mut base = cur_runs!();
                if !t.trim().is_empty() || !pending.is_empty() {
                    // мягкий перенос внутри абзаца — просто текст с \n
                    base.text = t.clone();
                    pending.push(base);
                }
            }
            Ev::Start(tag, attrs) => match tag {
                Tag::Hr => push_block(&mut stack, Block::Rule),
                Tag::Strong => style_stack.push(Style::default().with_bold()),
                Tag::Em => style_stack.push(Style::default().with_italic()),
                Tag::Del => style_stack.push(Style {
                    strike: true,
                    ..Style::default()
                }),
                Tag::Code => style_stack.push(Style::code_span()),
                Tag::A => {
                    style_stack.push(Style::link());
                    link_stack.push(attrs.href.clone().unwrap_or_default());
                }
                Tag::Img => {
                    let alt = attrs.alt.clone().unwrap_or_default();
                    let label = if alt.is_empty() {
                        "[img]".to_string()
                    } else {
                        format!("[img: {alt}]")
                    };
                    let mut base = cur_runs!();
                    base.st = Style::image();
                    base.text = label;
                    pending.push(base);
                }
                Tag::Br => {
                    let mut base = cur_runs!();
                    base.br = true;
                    pending.push(base);
                }
                Tag::P | Tag::H(_) | Tag::Th | Tag::Td => {}
                Tag::Li => {
                    flush_pending_para(&mut pending, &mut stack);
                    stack.push(Frame::Li(Vec::new()));
                }
                Tag::Blockquote => {
                    flush_pending_para(&mut pending, &mut stack);
                    stack.push(Frame::Quote(Vec::new()));
                }
                Tag::Ul => {
                    flush_pending_para(&mut pending, &mut stack);
                    stack.push(Frame::List {
                        ordered: false,
                        start: 0,
                        items: Vec::new(),
                    });
                }
                Tag::Ol => {
                    flush_pending_para(&mut pending, &mut stack);
                    stack.push(Frame::List {
                        ordered: true,
                        start: attrs.start.unwrap_or(1),
                        items: Vec::new(),
                    });
                }
                Tag::Thead => {
                    if let Some(t) = table.as_mut() {
                        t.in_head = true;
                    }
                }
                Tag::Tbody => {
                    if let Some(t) = table.as_mut() {
                        t.in_head = false;
                    }
                }
                Tag::Pre | Tag::Tr => {}
                Tag::Table => {
                    flush_pending_para(&mut pending, &mut stack);
                    table = Some(TableBuild {
                        aligns: Vec::new(),
                        head: Vec::new(),
                        rows: Vec::new(),
                        cur_row: Vec::new(),
                        in_head: false,
                    });
                }
            },
            Ev::End(tag) => match tag {
                Tag::Strong | Tag::Em | Tag::Del | Tag::Code => {
                    style_stack.pop();
                }
                Tag::A => {
                    style_stack.pop();
                    link_stack.pop();
                }
                Tag::P => {
                    let runs = std::mem::take(&mut pending);
                    push_block(&mut stack, Block::Para(runs));
                }
                Tag::H(lvl) => {
                    let runs = std::mem::take(&mut pending);
                    push_block(&mut stack, Block::Head(*lvl, runs));
                }
                Tag::Blockquote => {
                    if let Some(Frame::Quote(blocks)) = stack.pop() {
                        push_block(&mut stack, Block::Quote(blocks));
                    }
                }
                Tag::Li => {
                    if let Some(Frame::Li(blocks)) = stack.pop() {
                        let mut blocks = blocks;
                        if !pending.is_empty() {
                            blocks.push(Block::Para(std::mem::take(&mut pending)));
                        }
                        if let Some(Frame::List { items, .. }) = stack.last_mut() {
                            items.push(blocks);
                        }
                    }
                }
                Tag::Ul | Tag::Ol => {
                    if let Some(Frame::List {
                        ordered,
                        start,
                        items,
                    }) = stack.pop()
                    {
                        push_block(
                            &mut stack,
                            Block::List {
                                ordered,
                                start,
                                items,
                            },
                        );
                    }
                }
                Tag::Table => {
                    if let Some(t) = table.take() {
                        push_block(
                            &mut stack,
                            Block::Table {
                                aligns: t.aligns,
                                head: t.head,
                                rows: t.rows,
                            },
                        );
                    }
                }
                Tag::Thead | Tag::Tbody => {}
                Tag::Tr => {
                    if let Some(t) = table.as_mut() {
                        if t.in_head {
                            t.head = std::mem::take(&mut t.cur_row);
                        } else if !t.cur_row.is_empty() {
                            t.rows.push(std::mem::take(&mut t.cur_row));
                        }
                    }
                }
                Tag::Th | Tag::Td => {
                    if let Some(t) = table.as_mut() {
                        let runs = std::mem::take(&mut pending);
                        t.cur_row.push(runs);
                    }
                }
                Tag::Pre => {}
                Tag::Br | Tag::Hr | Tag::Img => {}
            },
            Ev::CodeBlock { lang, text } => {
                flush_pending_para(&mut pending, &mut stack);
                push_block(
                    &mut stack,
                    Block::Code {
                        lang: lang.clone(),
                        text: text.clone(),
                    },
                );
            }
        }
        // атрибут align заголовка обрабатываем на Start
        if let Ev::Start(Tag::Th, attrs) = ev {
            if let Some(t) = table.as_mut() {
                t.aligns.push(align_of(&attrs.align));
            }
        }
    }
    match stack.pop() {
        Some(Frame::Root(blocks)) => blocks,
        _ => Vec::new(),
    }
}

/// Pending-инлайны принадлежат ближайшему открытому контейнеру: при входе
/// в новый фрейм незакрытый абзац закрывается в текущем.
fn flush_pending_para(pending: &mut Vec<Run>, stack: &mut [Frame]) {
    if !pending.is_empty() {
        push_block(stack, Block::Para(std::mem::take(pending)));
    }
}

/// Слияние стилей: атрибуты — ИЛИ, цвет — сверху (run) поверх базового.
fn merge_style(base: Style, over: Style) -> Style {
    Style {
        bold: base.bold || over.bold,
        italic: base.italic || over.italic,
        dim: base.dim || over.dim,
        underline: base.underline || over.underline,
        strike: base.strike || over.strike,
        color: over.color.or(base.color),
    }
}

fn push_block(stack: &mut [Frame], b: Block) {
    for f in stack.iter_mut().rev() {
        if let Frame::Root(blocks) | Frame::Quote(blocks) | Frame::Li(blocks) = f {
            blocks.push(b);
            return;
        }
        // Frame::List пропускаем — блок уходит в ближайший контейнер-приёмник
        let Frame::List { .. } = f else {
            unreachable!()
        };
    }
}

/* ===== Фаза 2: блоки → строки → ANSI ===== */

pub fn render(html: &str, opts: &RenderOpts) -> String {
    let blocks = build_blocks(&tokenize(html));
    let mut out = String::new();
    render_blocks(&blocks, opts, Style::default(), 0, &mut out);
    out
}

fn render_blocks(
    blocks: &[Block],
    opts: &RenderOpts,
    base: Style,
    indent: usize,
    out: &mut String,
) {
    let mut first = true;
    for b in blocks {
        if !first {
            out.push('\n');
        }
        first = false;
        render_block(b, opts, base, indent, out);
    }
}

/// Строки блока (уже с ANSI), без завершающего перевода строки в конце блока.
fn render_block(b: &Block, opts: &RenderOpts, base: Style, indent: usize, out: &mut String) {
    match b {
        Block::Rule => {
            let line = "─".repeat(opts.width.saturating_sub(indent).max(3));
            push_styled(out, &line, &Style::border(), opts, indent);
        }
        Block::Head(lvl, runs) => {
            let st = match lvl {
                1 => Style::h1(),
                2 => Style::h2(),
                3 => Style::h3(),
                _ => Style::h_low(),
            };
            let lines = wrap_runs(runs, opts, width_of(opts, indent));
            for l in lines {
                emit_line(out, &l, merge_style(base, st), opts, indent);
            }
        }
        Block::Para(runs) => {
            let lines = wrap_runs(runs, opts, width_of(opts, indent));
            for l in lines {
                emit_line(out, &l, base, opts, indent);
            }
        }
        Block::Code { text, .. } => {
            // код не переносится никогда
            for l in text.strip_suffix('\n').unwrap_or(text).split('\n') {
                push_styled(
                    out,
                    l,
                    &merge_style(base, Style::code_block()),
                    opts,
                    indent + 4,
                );
            }
            if text.strip_suffix('\n').unwrap_or(text).is_empty() {
                // пустой блок кода — одна пустая строка с отступом
                push_styled(out, "", &Style::code_block(), opts, indent + 4);
            }
        }
        Block::Quote(blocks) => {
            // внутренний рендер в буфер с шириной − 2, затем префикс «│ »
            let inner_opts = RenderOpts {
                width: width_of(opts, indent).saturating_sub(2),
                ..*opts
            };
            let mut buf = String::new();
            render_blocks(
                blocks,
                &inner_opts,
                merge_style(base, Style::quote()),
                0,
                &mut buf,
            );
            let prefix = if opts.profile == Profile::Plain {
                "> "
            } else {
                "│ "
            };
            for line in buf.lines() {
                if opts.profile == Profile::Plain {
                    out.push_str(&" ".repeat(indent));
                    out.push_str("> ");
                } else {
                    out.push_str(&" ".repeat(indent));
                    out.push_str(&sgr_open(&Style::border(), opts.profile));
                    out.push_str(prefix);
                    out.push_str(RESET);
                }
                out.push_str(line);
                out.push('\n');
            }
        }
        Block::List {
            ordered,
            start,
            items,
        } => {
            let loose = items.iter().any(|it| {
                it.iter()
                    .filter(|b| matches!(b, Block::Para(_) | Block::Head(..)))
                    .count()
                    > 1
            });
            for (idx, it) in items.iter().enumerate() {
                let num = *start + idx as u64;
                let marker = if *ordered {
                    format!("{num}. ")
                } else if opts.profile == Profile::Plain {
                    "- ".to_string()
                } else {
                    "• ".to_string()
                };
                let mw = str_width(&marker);
                let mut marker_line = String::new();
                marker_line.push_str(&" ".repeat(indent));
                marker_line.push_str(&sgr_open(&Style::marker(), opts.profile));
                marker_line.push_str(&marker);
                marker_line.push_str(RESET);
                // первый абзац — сразу после маркера; блоки внутри пункта
                // разделяются переводом строки, последний — без него
                let mut first_inline = true;
                let last_idx = it.len().saturating_sub(1);
                for (bi, blk) in it.iter().enumerate() {
                    match blk {
                        Block::Para(runs) if first_inline && bi == 0 => {
                            let cont = indent + mw;
                            let lines = wrap_runs(runs, opts, width_of(opts, cont));
                            let mut ml = marker_line.clone();
                            if let Some(l) = lines.first() {
                                ml.push_str(&render_line_seg(l, opts, base));
                            }
                            ml.push('\n');
                            out.push_str(&ml);
                            for l in lines.iter().skip(1) {
                                out.push_str(&" ".repeat(cont));
                                out.push_str(&render_line_seg(l, opts, base));
                                out.push('\n');
                            }
                            first_inline = false;
                        }
                        _ => {
                            render_block(blk, opts, base, indent + mw, out);
                            if bi < last_idx {
                                out.push('\n');
                            }
                        }
                    }
                }
                if loose && !std::ptr::eq(it, items.last().unwrap()) {
                    out.push('\n');
                }
            }
        }
        Block::Table { aligns, head, rows } => {
            render_table(aligns, head, rows, opts, base, indent, out);
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn render_table(
    aligns: &[Align],
    head: &[Vec<Run>],
    rows: &[Vec<Vec<Run>>],
    opts: &RenderOpts,
    _base: Style,
    indent: usize,
    out: &mut String,
) {
    let ncols = head.len();
    if ncols == 0 {
        return;
    }
    let align_of_col = |i: usize| aligns.get(i).copied().unwrap_or(Align::Left);
    // ширины колонок по видимому тексту
    let plain = |runs: &[Run]| -> String { runs.iter().map(|r| r.text.as_str()).collect() };
    let mut widths: Vec<usize> = (0..ncols)
        .map(|i| {
            let mut w = str_width(&plain(&head[i]));
            for r in rows {
                if let Some(c) = r.get(i) {
                    w = w.max(str_width(&plain(c)));
                }
            }
            w.max(3)
        })
        .collect();
    // уместить в ширину: сжимаем самые широкие колонки
    let avail = width_of(opts, indent).saturating_sub(if opts.profile == Profile::Plain {
        2 * (ncols - 1)
    } else {
        2 * ncols + 1
    });
    while widths.iter().sum::<usize>() > avail {
        let (mi, _) = widths
            .iter()
            .enumerate()
            .max_by_key(|&(i, w)| (w * 1000 / (i + 1), i))
            .unwrap();
        if widths[mi] <= 3 {
            break;
        }
        widths[mi] -= 1;
    }
    let boxy = opts.profile != Profile::Plain;
    let border = Style::border();
    let border_sgr = sgr_open(&border, opts.profile);

    let cell_lines = |runs: &[Run], w: usize| -> Vec<Vec<Run>> {
        let lines = wrap_runs(runs, opts, w);
        if lines.is_empty() {
            vec![Vec::new()]
        } else {
            lines
        }
    };
    let hline = |l: char, m: char, r: char| -> String {
        let mut s = String::new();
        s.push_str(&" ".repeat(indent));
        s.push_str(&border_sgr);
        s.push(l);
        for (ci, w) in widths.iter().enumerate() {
            for _ in 0..w + 2 {
                s.push('─');
            }
            if ci + 1 < ncols {
                s.push(m);
            }
        }
        s.push(r);
        s.push_str(RESET);
        s
    };
    if boxy {
        out.push_str(&hline('┌', '┬', '┐'));
        out.push('\n');
        let head_cells: Vec<Vec<Vec<Run>>> = (0..ncols)
            .map(|ci| {
                cell_lines(
                    head.get(ci).map(|v| v.as_slice()).unwrap_or(&[]),
                    widths[ci],
                )
            })
            .collect();
        emit_box_row(out, &head_cells, &widths, &align_of_col, opts, indent, true);
        out.push_str(&hline('├', '┼', '┤'));
        out.push('\n');
        for (ri, r) in rows.iter().enumerate() {
            let cells: Vec<Vec<Vec<Run>>> = (0..ncols)
                .map(|ci| cell_lines(r.get(ci).map(|v| v.as_slice()).unwrap_or(&[]), widths[ci]))
                .collect();
            emit_box_row(out, &cells, &widths, &align_of_col, opts, indent, false);
            if ri + 1 < rows.len() {
                out.push_str(&hline('├', '┼', '┤'));
                out.push('\n');
            }
        }
        out.push_str(&hline('└', '┴', '┘'));
        out.push('\n');
    } else {
        let head_cells: Vec<Vec<Vec<Run>>> = (0..ncols)
            .map(|ci| {
                cell_lines(
                    head.get(ci).map(|v| v.as_slice()).unwrap_or(&[]),
                    widths[ci],
                )
            })
            .collect();
        emit_box_row(out, &head_cells, &widths, &align_of_col, opts, indent, true);
        for r in rows {
            let cells: Vec<Vec<Vec<Run>>> = (0..ncols)
                .map(|ci| cell_lines(r.get(ci).map(|v| v.as_slice()).unwrap_or(&[]), widths[ci]))
                .collect();
            emit_box_row(out, &cells, &widths, &align_of_col, opts, indent, false);
        }
    }
}

type Cells = Vec<Vec<Vec<Run>>>;

fn emit_box_row(
    out: &mut String,
    cells: &Cells,
    widths: &[usize],
    aligns: &dyn Fn(usize) -> Align,
    opts: &RenderOpts,
    indent: usize,
    head_row: bool,
) {
    let ncols = widths.len();
    let height = cells.iter().map(|c| c.len()).max().unwrap_or(1);
    let border_sgr = sgr_open(&Style::border(), opts.profile);
    let plain = opts.profile == Profile::Plain;
    for li in 0..height {
        out.push_str(&" ".repeat(indent));
        if !plain {
            out.push_str(&border_sgr);
            out.push('│');
            out.push_str(RESET);
        }
        for (ci, w) in widths.iter().enumerate() {
            let cl = cells
                .get(ci)
                .and_then(|c| c.get(li))
                .cloned()
                .unwrap_or_default();
            let text_w: usize = cl.iter().map(|r| str_width(&r.text)).sum();
            let (pad_l, pad_r) = match aligns(ci) {
                Align::Left => (0, w.saturating_sub(text_w)),
                Align::Right => (w.saturating_sub(text_w), 0),
                Align::Center => {
                    let p = w.saturating_sub(text_w);
                    (p / 2, p - p / 2)
                }
            };
            let mut line = String::new();
            line.push_str(&" ".repeat(pad_l));
            line.push_str(&render_line_seg(
                &cl,
                opts,
                if head_row {
                    Style::default().with_bold()
                } else {
                    Style::default()
                },
            ));
            line.push_str(&" ".repeat(pad_r));
            if plain {
                out.push_str(&line);
                if ci + 1 < ncols {
                    out.push_str("  ");
                }
            } else {
                out.push(' ');
                out.push_str(&line);
                out.push(' ');
                out.push_str(&border_sgr);
                out.push('│');
                out.push_str(RESET);
            }
        }
        out.push('\n');
    }
}

fn width_of(opts: &RenderOpts, indent: usize) -> usize {
    if !opts.wrap {
        // --no-wrap: строки не переносятся (кроме жёстких <br />)
        return usize::MAX / 4;
    }
    opts.width.saturating_sub(indent).max(8)
}

/// Стилизованная строка с отступом + RESET в конце.
fn push_styled(out: &mut String, text: &str, st: &Style, opts: &RenderOpts, indent: usize) {
    out.push_str(&" ".repeat(indent));
    let sgr = sgr_open(st, opts.profile);
    if !sgr.is_empty() {
        out.push_str(&sgr);
        out.push_str(text);
        out.push_str(RESET);
    } else {
        out.push_str(text);
    }
    out.push('\n');
}

/// Одна строка из атомов с минимальной сменой SGR; возвращает строку ANSI
/// (без отступа и без '\n').
fn render_line_seg(atoms: &[Run], opts: &RenderOpts, base: Style) -> String {
    let mut out = String::new();
    emit_line_into(&mut out, atoms, base, opts);
    out
}

fn emit_line(out: &mut String, atoms: &[Run], base: Style, opts: &RenderOpts, indent: usize) {
    out.push_str(&" ".repeat(indent));
    emit_line_into(out, atoms, base, opts);
    out.push('\n');
}

fn emit_line_into(out: &mut String, atoms: &[Run], base: Style, opts: &RenderOpts) {
    let mut cur = Style::default();
    let mut opened = false;
    for a in atoms {
        if a.br {
            continue; // жёсткий перенос обрабатывается в wrap_runs (split)
        }
        let eff = merge_style(base, a.st);
        let sgr = sgr_open(&eff, opts.profile);
        if sgr != sgr_open(&cur, opts.profile) {
            if sgr.is_empty() {
                // возврат к умолчанию — явный RESET, иначе прежний стиль течёт дальше
                out.push_str(RESET);
                opened = false;
            } else {
                out.push_str(&sgr);
                opened = true;
            }
            cur = eff;
        }
        let text = &a.text;
        if let Some(href) = &a.link {
            if opts.osc8 && opts.profile != Profile::Plain {
                out.push_str(&osc8_open(href));
                out.push_str(text);
                out.push_str(OSC8_CLOSE);
            } else {
                // подсказку адреса добавляет wrap_runs атомом — здесь только текст
                out.push_str(text);
            }
        } else {
            out.push_str(text);
        }
    }
    if opened {
        out.push_str(RESET);
    }
}

/// Разбивка инлайнов на строки по ширине: слова, жёсткие переносы,
/// жёсткий разрыв сверхдлинных слов.
fn wrap_runs(runs: &[Run], opts: &RenderOpts, width: usize) -> Vec<Vec<Run>> {
    // атомы: слова (без пробелов) с клеем для ссылочных хвостов
    enum Tok {
        Word {
            text: String,
            st: Style,
            link: Option<String>,
        },
        Br,
    }
    let mut toks: Vec<Tok> = Vec::new();
    for r in runs {
        if r.br {
            toks.push(Tok::Br);
            continue;
        }
        // слова: сплит по пробелам и мягким \n
        let mut words: Vec<String> = Vec::new();
        let mut curw = String::new();
        for ch in r.text.chars() {
            if ch == ' ' || ch == '\n' {
                if !curw.is_empty() {
                    words.push(std::mem::take(&mut curw));
                }
            } else {
                curw.push(ch);
            }
        }
        if !curw.is_empty() {
            words.push(curw);
        }
        for w in words {
            toks.push(Tok::Word {
                text: w,
                st: r.st,
                link: r.link.clone(),
            });
        }
    }
    // подсказки ссылок добавляются в render (зависят от opts)
    let mut lines: Vec<Vec<Run>> = Vec::new();
    let mut cur: Vec<Run> = Vec::new();
    let mut cur_w = 0usize;
    let mut need_space = false;
    for t in toks {
        match t {
            Tok::Br => {
                lines.push(std::mem::take(&mut cur));
                cur_w = 0;
                need_space = false;
            }
            Tok::Word { text, st, link } => {
                // подсказка адреса добавляется к последнему слову ссылки
                let mut pieces: Vec<(String, Style, Option<String>, bool)> = Vec::new();
                if let Some(href) = &link {
                    // mailto-префикс не делает адрес «другим» — подсказка не нужна
                    let mailto_same = href == &format!("mailto:{text}");
                    if !(opts.osc8 && opts.profile != Profile::Plain)
                        && href != &text
                        && !mailto_same
                    {
                        pieces.push((text.clone(), st, Some(href.clone()), false));
                        let hint = if opts.profile == Profile::Plain {
                            format!(" <{href}>")
                        } else {
                            format!(" ({href})")
                        };
                        pieces.push((hint, Style::default().with_dim(), None, true));
                    } else {
                        pieces.push((text.clone(), st, Some(href.clone()), false));
                    }
                } else {
                    pieces.push((text.clone(), st, None, false));
                }
                for (ptext, pst, plink, glue) in pieces {
                    let pw = str_width(&ptext);
                    let space_w = if need_space && !glue { 1 } else { 0 };
                    if cur_w + space_w + pw > width && !cur.is_empty() {
                        lines.push(std::mem::take(&mut cur));
                        cur_w = 0;
                        need_space = false;
                    }
                    if !cur.is_empty() && need_space && !glue {
                        cur.push(Run {
                            text: " ".to_string(),
                            st: Style::default(),
                            link: None,
                            br: false,
                        });
                    }
                    // сверхдлинное слово — жёсткий разрыв
                    if pw > width && width > 1 && cur.is_empty() {
                        let mut piece = String::new();
                        for ch in ptext.chars() {
                            let cw = crate::width::char_width(ch);
                            if cur_w + cw > width && !piece.is_empty() {
                                cur.push(Run {
                                    text: std::mem::take(&mut piece),
                                    st: pst,
                                    link: plink.clone(),
                                    br: false,
                                });
                                lines.push(std::mem::take(&mut cur));
                                cur_w = 0;
                            }
                            piece.push(ch);
                            cur_w += cw;
                        }
                        if !piece.is_empty() {
                            cur.push(Run {
                                text: piece,
                                st: pst,
                                link: plink,
                                br: false,
                            });
                        }
                        need_space = true;
                    } else {
                        cur.push(Run {
                            text: ptext,
                            st: pst,
                            link: plink,
                            br: false,
                        });
                        cur_w += space_w + pw;
                        need_space = true;
                    }
                }
            }
        }
    }
    if !cur.is_empty() {
        lines.push(cur);
    }
    if lines.is_empty() {
        lines.push(Vec::new());
    }
    lines
}
