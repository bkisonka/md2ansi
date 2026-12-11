//! Терминальный рендер (md2ansi): HTML парсера → события → блоки →
//! раскладка с переносом по ширине терминала → ANSI. Фаза 1 строит блоки,
//! фаза 2 рендерит с учётом профиля цвета, OSC 8 и ширины.

use crate::ansi::{osc8_open, sgr_open, Profile, Style, OSC8_CLOSE, RESET};
use crate::highlight::{self, Highlighter};
use crate::html_events::{tokenize, Ev, Tag};
use crate::math::{self, MathMode, Scripts};
use crate::width::{char_width, str_width};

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
    /// формулы: нарисованные (`$x^2$` → `x²`) или исходник LaTeX
    pub math: MathMode,
    /// степени и индексы: знаками Unicode, где они есть, или всегда `^` и `_`
    pub scripts: Scripts,
}

#[derive(Clone, Debug)]
struct Run {
    text: String,
    st: Style,
    link: Option<String>,
    /// последнее слово ссылки: подсказка адреса приклеивается сюда — одна на ссылку
    link_end: bool,
    /// жёсткий перенос (<br />)
    br: bool,
    /// формула ($…$) показана исходником: одно слово, перенос внутри запрещён
    math: bool,
}

enum Block {
    Head(u8, Vec<Run>),
    Para(Vec<Run>),
    /// код-блок; с языком `math` — блок формулы (картинка или исходник)
    Code {
        lang: Option<String>,
        text: String,
    },
    Quote(Vec<Block>),
    List {
        ordered: bool,
        start: u64,
        items: Vec<ListItem>,
    },
    Table {
        aligns: Vec<Align>,
        head: Vec<Vec<Run>>,
        rows: Vec<Vec<Vec<Run>>>,
    },
    Rule,
}

struct ListItem {
    blocks: Vec<Block>,
    /// пункт loose-списка (в источнике между пунктами пустые строки)
    loose: bool,
}

/* ===== Фаза 1: события → блоки ===== */

enum Frame {
    Root(Vec<Block>),
    Quote(Vec<Block>),
    Li {
        blocks: Vec<Block>,
        /// «<li>» + перевод строки: тело пункта начинается с блока
        block_start: bool,
    },
    List {
        ordered: bool,
        start: u64,
        items: Vec<ListItem>,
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

fn build_blocks(evs: &[Ev], opts: &RenderOpts) -> Vec<Block> {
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
                link_end: false,
                br: false,
                math: false,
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
                // таб в бегущем тексте — обычный пробел (сырой таб в выводе
                // рвал бы расчёт ширины; в кодовых блоках он раскрывается при рендере)
                let t = &t.replace('\t', " ");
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
                Tag::P | Tag::Th | Tag::Td | Tag::H(_) => {}
                Tag::Li => {
                    flush_pending_para(&mut pending, &mut stack);
                    stack.push(Frame::Li {
                        blocks: Vec::new(),
                        block_start: attrs.block_start,
                    });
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
                    // подсказку адреса получает последнее слово ссылки
                    if let Some(last) = pending.last_mut() {
                        if last.link.is_some() {
                            last.link_end = true;
                        }
                    }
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
                    if let Some(Frame::Li {
                        mut blocks,
                        block_start,
                    }) = stack.pop()
                    {
                        // loose-список узнаётся по «<li>» + перевод перед абзацем:
                        // tight-пункт абзацем не начинается. У пункта, начатого
                        // с блока (список, код), перевод есть и в tight-списке
                        let loose = block_start && matches!(blocks.first(), Some(Block::Para(_)));
                        if !pending.is_empty() {
                            blocks.push(Block::Para(std::mem::take(&mut pending)));
                        }
                        if let Some(Frame::List { items, .. }) = stack.last_mut() {
                            items.push(ListItem { blocks, loose });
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
            Ev::Math(text) => {
                let mut base = cur_runs!();
                // нарисованная формула — обычный текст абзаца: переносится по
                // своим пробелам (они стоят только у знаков операций)
                if opts.math == MathMode::Render {
                    if let Some(body) = formula_body(text) {
                        base.text = math::inline(body, opts.scripts);
                        pending.push(base);
                        continue;
                    }
                }
                // исходник — единый неразрывный узел в роли инлайн-кода. Таб, как
                // и во всём бегущем тексте, — пробел: сырой таб рывал бы расчёт
                // ширины; мягкие переносы парсер уже заменил пробелами
                base.st = merge_style(base.st, Style::code_span());
                base.text = text.replace('\t', " ");
                base.math = true;
                pending.push(base);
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

/// Текст формулы без разделителей: `$…$`, `$$…$$`, `\(…\)` или `\[…\]`.
fn formula_body(text: &str) -> Option<&str> {
    // пара `$$` — раньше одиночного `$`
    const PAIRS: [(&str, &str); 4] = [("$$", "$$"), ("$", "$"), ("\\(", "\\)"), ("\\[", "\\]")];
    let (open, close) = PAIRS.iter().find(|(open, _)| text.starts_with(*open))?;
    text.strip_prefix(*open)?.strip_suffix(*close)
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
        match f {
            Frame::Root(blocks) | Frame::Quote(blocks) => {
                blocks.push(b);
                return;
            }
            Frame::Li { blocks, .. } => {
                blocks.push(b);
                return;
            }
            // Frame::List пропускаем — блок уходит в ближайший контейнер-приёмник
            Frame::List { .. } => {}
        }
    }
}

/* ===== Фаза 2: блоки → строки → ANSI ===== */

pub fn render(html: &str, opts: &RenderOpts) -> String {
    let blocks = build_blocks(&tokenize(html), opts);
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
        // пустой блок (цитата без содержимого) — не блок, а пустота: иначе от
        // него остаётся лишняя пустая строка
        let mut buf = String::new();
        render_block(b, opts, base, indent, &mut buf);
        if buf.is_empty() {
            continue;
        }
        if !first {
            out.push('\n');
        }
        first = false;
        out.push_str(&buf);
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
            // без атрибутов заголовок не отличить от абзаца: уровни 1–2 получают
            // подчёркивание (как в plain-тексте), 3–6 — решётки своего уровня
            let text = opts.profile == Profile::Text;
            let mut decorated;
            let runs = if text && *lvl >= 3 {
                decorated = Vec::with_capacity(runs.len() + 1);
                decorated.push(Run {
                    text: format!("{} ", "#".repeat(*lvl as usize)),
                    st: Style::default(),
                    link: None,
                    link_end: false,
                    br: false,
                    math: false,
                });
                decorated.extend_from_slice(runs);
                &decorated
            } else {
                runs
            };
            let width = width_of(opts, indent);
            let lines = wrap_runs(runs, opts, width);
            for l in &lines {
                emit_line(out, l, merge_style(base, st), opts, indent);
            }
            if text && *lvl <= 2 {
                let w = lines
                    .iter()
                    .map(|l| l.iter().map(|r| str_width(&r.text)).sum::<usize>())
                    .max()
                    .unwrap_or(0)
                    .min(width);
                out.push_str(&" ".repeat(indent));
                let bar = if *lvl == 1 { '=' } else { '-' };
                out.push_str(&bar.to_string().repeat(w));
                out.push('\n');
            }
        }
        Block::Para(runs) => {
            let lines = wrap_runs(runs, opts, width_of(opts, indent));
            for l in lines {
                emit_line(out, &l, base, opts, indent);
            }
        }
        Block::Code { lang, text }
            if opts.math == MathMode::Render && lang.as_deref() == Some("math") =>
        {
            render_formula(text, opts, base, indent, out)
        }
        Block::Code { lang, text } => {
            // код не переносится никогда; табы раскрываются до 4-колоночных стопов
            // (как их понимает парсер), чтобы раскладка не зависела от настроек
            // терминала или просмотрщика
            let st = merge_style(base, Style::code_block());
            let mut highlighter = highlight::lang_of(lang.as_deref()).map(Highlighter::new);
            for l in text.strip_suffix('\n').unwrap_or(text).split('\n') {
                let expanded = expand_tabs(l);
                if expanded.is_empty() {
                    out.push('\n'); // пустая строка — без отступа и без SGR
                    continue;
                }
                out.push_str(&" ".repeat(indent + 4));
                match &mut highlighter {
                    Some(h) => {
                        let runs: Vec<Run> = h
                            .highlight_line(&expanded)
                            .into_iter()
                            .map(|(seg, tok)| Run {
                                text: seg,
                                st: highlight::style_of(tok),
                                link: None,
                                link_end: false,
                                br: false,
                                math: false,
                            })
                            .collect();
                        emit_line_into(out, &runs, st, opts);
                    }
                    None => push_text(out, &expanded, &st, opts),
                }
                out.push('\n');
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
            let plain = opts.profile.is_plain();
            for line in buf.lines() {
                if plain {
                    out.push_str(&" ".repeat(indent));
                    out.push_str("> ");
                } else {
                    out.push_str(&" ".repeat(indent));
                    out.push_str(&sgr_open(&Style::border(), opts.profile));
                    out.push_str("│ ");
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
            // loose-список: между пунктами — пустая строка, как в источнике
            let loose = items.iter().any(|it| it.loose);
            for (idx, it) in items.iter().enumerate() {
                let num = *start + idx as u64;
                let marker = if *ordered {
                    format!("{num}. ")
                } else if opts.profile.is_plain() {
                    "- ".to_string()
                } else {
                    "• ".to_string()
                };
                let mw = str_width(&marker);
                let marker_sgr = sgr_open(&Style::marker(), opts.profile);
                let mut marker_line = " ".repeat(indent);
                if marker_sgr.is_empty() {
                    // текстовые профили: ни открывателя, ни RESET
                    marker_line.push_str(&marker);
                } else {
                    marker_line.push_str(&marker_sgr);
                    marker_line.push_str(&marker);
                    marker_line.push_str(RESET);
                }
                // первый абзац — сразу после маркера; блоки внутри пункта
                // разделяются переводом строки, последний — без него
                let last_idx = it.blocks.len().saturating_sub(1);
                for (bi, blk) in it.blocks.iter().enumerate() {
                    match blk {
                        Block::Para(runs) if bi == 0 => {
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
                        }
                        _ => {
                            // пункт, начатый с блока (вложенный список, код…):
                            // маркер — отдельной строкой, иначе он теряется
                            if bi == 0 {
                                out.push_str(&marker_line);
                                out.push('\n');
                            }
                            // выключной формуле нужна отбивка и от первой строки пункта
                            let formula = matches!(blk, Block::Code { lang, .. } if lang.as_deref() == Some("math"))
                                && opts.math == MathMode::Render;
                            if bi == 1 && formula {
                                out.push('\n');
                            }
                            render_block(blk, opts, base, indent + mw, out);
                            if bi < last_idx {
                                out.push('\n');
                            }
                        }
                    }
                }
                if loose && idx + 1 < items.len() {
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
    let avail = width_of(opts, indent).saturating_sub(if opts.profile.is_plain() {
        2 * (ncols - 1)
    } else {
        2 * ncols + 1
    });
    // сжимаем самую широкую колонку, у которой ещё есть запас; запаса нет ни у
    // одной — таблица неизбежно шире поля (минимум 3 клетки на колонку)
    loop {
        if widths.iter().sum::<usize>() <= avail {
            break;
        }
        let Some(mi) = (0..ncols)
            .filter(|&i| widths[i] > 3)
            .max_by_key(|&i| widths[i])
        else {
            break;
        };
        widths[mi] -= 1;
    }
    let boxy = !opts.profile.is_plain();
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
    let plain = opts.profile.is_plain();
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

/// Выключная формула: картина построчно, целиком по центру свободной ширины
/// (каждую строку по её ширине не центрируем — картина съедет).
fn render_formula(text: &str, opts: &RenderOpts, base: Style, indent: usize, out: &mut String) {
    let lines = math::display(text, width_of(opts, indent), opts.scripts);
    let w = lines.iter().map(|l| str_width(l)).max().unwrap_or(0);
    // без переноса строк ширина бывает «бесконечной» (usize::MAX / 4) —
    // тогда центрировать не по чему, формула идёт от края
    let room = if opts.width < usize::MAX / 8 {
        opts.width.saturating_sub(indent)
    } else {
        0
    };
    let lead = if room > w {
        indent + (room - w) / 2
    } else {
        indent
    };
    for l in &lines {
        if l.is_empty() {
            out.push('\n');
        } else {
            push_styled(out, l, &base, opts, lead);
        }
    }
}

fn width_of(opts: &RenderOpts, indent: usize) -> usize {
    if !opts.wrap {
        // --no-wrap: строки не переносятся (кроме жёстких <br />)
        return usize::MAX / 4;
    }
    // отступ вычитается из ширины терминала, а не наоборот: минимум в 8 клеток
    // применялся ПОСЛЕ вычета, и строка в пункте списка выходила шире самого
    // терминала (при --width 8 содержимое получало 8 клеток плюс маркер)
    opts.width.saturating_sub(indent).max(1)
}

/// Стилизованная строка с отступом + RESET в конце.
fn push_styled(out: &mut String, text: &str, st: &Style, opts: &RenderOpts, indent: usize) {
    out.push_str(&" ".repeat(indent));
    push_text(out, text, st, opts);
    out.push('\n');
}

/// Стилизованный текст + RESET в конце (без отступа и без '\n').
fn push_text(out: &mut String, text: &str, st: &Style, opts: &RenderOpts) {
    let sgr = sgr_open(st, opts.profile);
    if !sgr.is_empty() {
        out.push_str(&sgr);
        out.push_str(text);
        out.push_str(RESET);
    } else {
        out.push_str(text);
    }
}

/// Табы до 4-колоночных стопов от начала строки: код печатается с отступом,
/// кратным 4, так что его стопы совпадают с таб-стопками парсера.
fn expand_tabs(line: &str) -> String {
    if !line.contains('\t') {
        return line.to_string();
    }
    let mut out = String::with_capacity(line.len() + 8);
    let mut col = 0usize;
    for ch in line.chars() {
        if ch == '\t' {
            let n = 4 - col % 4;
            out.push_str(&" ".repeat(n));
            col += n;
        } else {
            col += crate::width::char_width(ch);
            out.push(ch);
        }
    }
    out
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
    // открыватель текущего стиля: сравнение по готовой строке, а не по Style —
    // sgr_open на каждый атом считался дважды
    let mut cur_sgr = sgr_open(&Style::default(), opts.profile);
    let mut opened = false;
    for a in atoms {
        if a.br {
            continue; // жёсткий перенос обрабатывается в wrap_runs (split)
        }
        let sgr = sgr_open(&merge_style(base, a.st), opts.profile);
        if sgr != cur_sgr {
            if sgr.is_empty() {
                // возврат к умолчанию — явный RESET, иначе прежний стиль течёт дальше
                out.push_str(RESET);
                opened = false;
            } else {
                out.push_str(&sgr);
                opened = true;
            }
            cur_sgr = sgr;
        }
        let text = &a.text;
        if let Some(href) = &a.link {
            // Text — без единого escape-байта: гиперссылка только там, где ANSI
            // уместен (в Plain её нет, как и в Text; разница — в атрибутах)
            if opts.osc8 && !opts.profile.is_plain() {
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
/// жёсткий разрыв сверхдлинных слов. Слово — текст между пробелами: границы
/// стилей (курсив, код, ссылка) слово не разрывают, иначе «**жирный**,»
/// печатался бы с пробелом перед запятой, а «a`b`c» — с пробелами внутри.
fn wrap_runs(runs: &[Run], opts: &RenderOpts, width: usize) -> Vec<Vec<Run>> {
    enum Tok {
        /// слово: одна или несколько стилевых частей без пробелов между ними
        Word(Vec<Run>),
        Br,
    }

    /// Дописать в слово накопленную часть прогона `r`; `last` — конец прогона.
    fn piece(word: &mut Vec<Run>, curw: &mut String, r: &Run, last: bool) {
        if !curw.is_empty() {
            word.push(Run {
                text: std::mem::take(curw),
                st: r.st,
                link: r.link.clone(),
                link_end: r.link_end && last,
                br: false,
                math: false,
            });
        }
    }

    let mut toks: Vec<Tok> = Vec::new();
    let mut word: Vec<Run> = Vec::new();
    let mut curw = String::new();
    for r in runs {
        if r.br {
            piece(&mut word, &mut curw, r, false);
            if !word.is_empty() {
                toks.push(Tok::Word(std::mem::take(&mut word)));
            }
            toks.push(Tok::Br);
            continue;
        }
        if r.math {
            // формула — неразрывная ЧАСТЬ слова: пробелы внутри неё слово не
            // делят, но и склеенный с ней текст (запятая, «см.») не отбивается
            // от неё — иначе «$x$,» рвётся перед запятой или печатается с
            // пробелом перед ней. От соседних слов её отделяют их же пробелы
            word.push(r.clone());
            continue;
        }
        for ch in r.text.chars() {
            if ch == ' ' || ch == '\n' {
                piece(&mut word, &mut curw, r, false);
                if !word.is_empty() {
                    toks.push(Tok::Word(std::mem::take(&mut word)));
                }
            } else {
                curw.push(ch);
            }
        }
        piece(&mut word, &mut curw, r, true);
    }
    if !word.is_empty() {
        toks.push(Tok::Word(word));
    }

    // подсказки адресов добавляются здесь (зависят от opts): к последнему слову
    // ссылки, без пробела; живая гиперссылка (OSC 8) подсказки не требует
    let live_link = opts.osc8 && !opts.profile.is_plain();
    // Слово → куски: разрыв строки возможен только перед подсказкой адреса
    // (она клеится к слову без пробела, но, не поместившись в остаток строки,
    // уходит на следующую целиком); остальное слово неразрывно.
    let expand = |word: Vec<Run>| -> Vec<Vec<Run>> {
        let mut chunks: Vec<Vec<Run>> = vec![Vec::with_capacity(word.len())];
        for mut part in word {
            let hint_for = part.link_end && part.link.is_some() && !live_link;
            part.link_end = false;
            let Some(href) = part.link.clone().filter(|_| hint_for) else {
                chunks.last_mut().expect("кусок всегда есть").push(part);
                continue;
            };
            // mailto-префикс не делает адрес «другим» — подсказка не нужна
            if href == part.text || href == format!("mailto:{}", part.text) {
                chunks.last_mut().expect("кусок всегда есть").push(part);
                continue;
            }
            let hint = if opts.profile.is_plain() {
                format!(" <{href}>")
            } else {
                format!(" ({href})")
            };
            chunks.last_mut().expect("кусок всегда есть").push(part);
            chunks.push(vec![Run {
                text: hint,
                st: Style::default().with_dim(),
                link: None,
                link_end: false,
                br: false,
                math: false,
            }]);
        }
        chunks
    };

    /// Дописать группу атомов; не помещающуюся в строку — жёстко по клеткам.
    fn push_atoms(
        cur: &mut Vec<Run>,
        cur_w: &mut usize,
        lines: &mut Vec<Vec<Run>>,
        atoms: Vec<Run>,
        width: usize,
    ) {
        for a in atoms {
            let mut text = String::new();
            for ch in a.text.chars() {
                let cw = char_width(ch);
                // перенос — если строка уже не пуста, даже когда это первый знак
                // атома: иначе граница стилей ровно на правом краю давала строку
                // на клетку шире ширины
                if *cur_w + cw > width && (!text.is_empty() || !cur.is_empty()) {
                    cur.push(Run {
                        text: std::mem::take(&mut text),
                        ..a.clone()
                    });
                    lines.push(std::mem::take(cur));
                    *cur_w = 0;
                }
                text.push(ch);
                *cur_w += cw;
            }
            if !text.is_empty() {
                cur.push(Run { text, ..a });
            }
        }
    }

    let width_of = |atoms: &[Run]| -> usize { atoms.iter().map(|a| str_width(&a.text)).sum() };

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
            Tok::Word(w) => {
                for (ci, mut chunk) in expand(w).into_iter().enumerate() {
                    let cw = width_of(&chunk);
                    if ci == 0 {
                        if need_space && !cur.is_empty() {
                            // слово переносится целиком; иначе клеится к строке через пробел
                            if cur_w + 1 + cw > width {
                                lines.push(std::mem::take(&mut cur));
                                cur_w = 0;
                            } else {
                                cur.push(Run {
                                    text: " ".to_string(),
                                    st: Style::default(),
                                    link: None,
                                    link_end: false,
                                    br: false,
                                    math: false,
                                });
                                cur_w += 1;
                            }
                        }
                    } else if cur_w + cw > width && !cur.is_empty() {
                        lines.push(std::mem::take(&mut cur));
                        cur_w = 0;
                        // с начала строки ведущий пробел подсказки не нужен
                        if let Some(first) = chunk.first_mut() {
                            if first.text.starts_with(' ') {
                                first.text.remove(0);
                            }
                        }
                    }
                    push_atoms(&mut cur, &mut cur_w, &mut lines, chunk, width);
                }
                need_space = true;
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

#[cfg(test)]
mod tests {
    use super::*;

    fn render_md(md: &str, profile: Profile, width: usize) -> String {
        render_with(md, profile, width, MathMode::Render)
    }

    fn render_with(md: &str, profile: Profile, width: usize, math: MathMode) -> String {
        render_scripts(md, profile, width, Scripts::Unicode, math)
    }

    fn render_scripts(
        md: &str,
        profile: Profile,
        width: usize,
        scripts: Scripts,
        math: MathMode,
    ) -> String {
        render(
            &crate::parse_markdown(md),
            &RenderOpts {
                profile,
                width,
                wrap: true,
                osc8: false,
                math,
                scripts,
            },
        )
    }

    /// Тот же рендер, но с включёнными гиперссылками OSC 8.
    fn render_osc8(md: &str, profile: Profile, width: usize) -> String {
        render(
            &crate::parse_markdown(md),
            &RenderOpts {
                profile,
                width,
                wrap: true,
                osc8: true,
                math: MathMode::Render,
                scripts: Scripts::Unicode,
            },
        )
    }

    /// Text — «ни одного escape-байта», и `--osc8` этого не отменяет: раньше
    /// профиль Text проходил проверку `!= Profile::Plain` и печатал OSC 8,
    /// да ещё и подсказку адреса следом — ссылка выходила дважды.
    #[test]
    fn text_profile_has_no_osc8() {
        assert_eq!(
            render_osc8("[x](https://e.com/a)\n", Profile::Text, 60),
            "x <https://e.com/a>\n"
        );
        // Plain: атрибуты есть, цвета и escape-гиперссылок нет — только подсказка
        let out = render_osc8("[x](https://e.com/a)\n", Profile::Plain, 60);
        assert!(!out.contains("\x1b]8;;"), "{out:?}");
        assert!(out.contains("<https://e.com/a>"), "{out:?}");
        // в цветном профиле — живая гиперссылка, без подсказки
        let out = render_osc8("[x](https://e.com/a)\n", Profile::C256, 60);
        assert!(out.contains("\x1b]8;;https://e.com/a\x1b\\"), "{out:?}");
        assert!(!out.contains("<https://e.com/a>"), "{out:?}");
    }

    /// Граница стилей ровно на правом краю: строка уходила на клетку шире
    /// ширины (`text` в push_atoms пуст в начале каждого атома).
    #[test]
    fn style_boundary_at_the_right_edge_does_not_overflow() {
        assert_eq!(
            render_md("aaaaaaaaaa*bb*\n", Profile::Text, 10),
            "aaaaaaaaaa\nbb\n"
        );
        // выделение при этом на месте
        let out = render_md("aaaaaaaaaa*bb*\n", Profile::Plain, 10);
        assert!(out.contains("\x1b[3mbb\x1b[0m"), "{out:?}");
        // в ячейке таблицы переполнение ломало выравнивание соседей
        let out = render_md(
            "| a | b |\n|---|---|\n| aaaaaaaaaa*bb* | x |\n",
            Profile::Text,
            24,
        );
        for line in out.lines() {
            assert!(str_width(line) <= 24, "{line:?}");
        }
    }

    /// Сжатие колонок сдавалось на первой колонке, дошедшей до минимума:
    /// таблица выходила вдвое шире, чем могла.
    #[test]
    fn wide_table_is_shrunk_to_the_field() {
        // 6 колонок по минимум 3 клетки + 5 разделителей по 2
        let md = "| c0 | c1 | c2 | c3 | c4 | c5 |\n|---|---|---|---|---|---|\n\
                  | aaaa | bbbb | cccc | dddd | eeee | ffff |\n";
        let out = render_md(md, Profile::Text, 20);
        for line in out.lines() {
            assert!(str_width(line) <= 28, "{line:?} — {}", str_width(line));
        }
        // 8 колонок по 20 знаков в 40 клеток: раньше выходило 112
        let mut wide = String::from("|");
        for i in 0..8 {
            wide.push_str(&format!(" c{i} |"));
        }
        wide.push_str("\n|");
        for _ in 0..8 {
            wide.push_str("---|");
        }
        wide.push_str("\n|");
        for _ in 0..8 {
            wide.push_str(" xxxxxxxxxxxxxxxxxxxx |");
        }
        wide.push('\n');
        let out = render_md(&wide, Profile::Text, 40);
        for line in out.lines() {
            assert!(str_width(line) <= 40, "{} клеток", str_width(line));
        }
    }

    /// Пустая цитата не даёт лишней пустой строки: от неё оставался один
    /// разделитель блоков.
    #[test]
    fn empty_quote_is_not_a_blank_block() {
        assert_eq!(render_md("a\n\n>\n\nb\n", Profile::Text, 60), "a\n\nb\n");
        assert_eq!(
            render_md("a\n\nb\n", Profile::Text, 60),
            "a\n\nb\n",
            "без цитаты — то же"
        );
        assert_eq!(
            render_md("> a\n\n>\n\n> b\n", Profile::Text, 60),
            "> a\n\n> b\n",
            "пустая цитата между двумя непустыми: одна пустая строка, а не две"
        );
    }

    #[test]
    fn code_tabs_expand_to_four_column_stops() {
        let out = render_md(
            "```\nfn\tmain() {\n\tlet x\t= 1;\n}\n```\n",
            Profile::Plain,
            60,
        );
        assert_eq!(
            out, "    fn  main() {\n        let x   = 1;\n    }\n",
            "таб — до стопки, кратной 4, а не настройкам терминала"
        );
    }

    #[test]
    fn inline_tab_is_a_space() {
        assert_eq!(render_md("a\tb `x\ty`\n", Profile::Plain, 60), "a b x y\n");
    }

    #[test]
    fn empty_code_block_is_one_empty_line() {
        assert_eq!(render_md("```\n```\n", Profile::Plain, 60), "\n");
    }

    #[test]
    fn blank_code_lines_have_no_indent_or_sgr() {
        let out = render_md("```sh\na\n\nb\n```\n", Profile::C256, 60);
        assert_eq!(
            out,
            "    \x1b[38;5;245ma\x1b[0m\n\n    \x1b[38;5;245mb\x1b[0m\n"
        );
    }

    #[test]
    fn code_is_highlighted_by_language() {
        let out = render_md("```rust\nlet x = 1; // коммент\n```\n", Profile::C256, 60);
        assert!(out.starts_with("    \x1b[1;38;5;141mlet"), "{out:?}");
        assert!(out.contains("\x1b[38;5;81m1"), "{out:?}");
        assert!(out.contains("\x1b[3;38;5;243m// коммент"), "{out:?}");
        // блок без языка не подсвечивается: угаданный язык плодит ложные срабатывания
        let out = render_md("```\nlet x = 1;\n```\n", Profile::C256, 60);
        assert_eq!(out, "    \x1b[38;5;245mlet x = 1;\x1b[0m\n");
        // подсветка расширяет табы до того, как режет на токены
        let out = render_md("```rust\n\tlet x;\n```\n", Profile::C256, 60);
        assert!(
            out.starts_with("    \x1b[38;5;245m    \x1b[1;38;5;141mlet"),
            "{out:?}"
        );
    }

    #[test]
    fn list_item_starting_with_block_keeps_marker() {
        assert_eq!(
            render_md("- - a\n", Profile::Plain, 60),
            "\x1b[1m- \x1b[0m\n  \x1b[1m- \x1b[0ma\n"
        );
        let out = render_md("- ```\n  x\n  ```\n", Profile::Plain, 60);
        assert_eq!(out, "\x1b[1m- \x1b[0m\n      x\n");
    }

    #[test]
    fn loose_list_keeps_blank_lines_between_items() {
        let tight = render_md("- a\n- b\n", Profile::Plain, 60);
        assert_eq!(tight, "\x1b[1m- \x1b[0ma\n\x1b[1m- \x1b[0mb\n");
        let loose = render_md("- a\n\n- b\n", Profile::Plain, 60);
        assert_eq!(loose, "\x1b[1m- \x1b[0ma\n\n\x1b[1m- \x1b[0mb\n");
        // пункт, начатый с блока, в tight-списке — не признак loose
        let tight_blocks = render_md("- ```\n  x\n  ```\n- b\n", Profile::Plain, 60);
        assert_eq!(
            tight_blocks,
            "\x1b[1m- \x1b[0m\n      x\n\x1b[1m- \x1b[0mb\n"
        );
    }

    #[test]
    fn text_profile_has_no_escapes_and_marks_headings() {
        let md = "# Один\n## Два\n### Три\n\nТекст *акцент* `код` и [ссылка](https://example.com).\n\n- пункт\n";
        let out = render_md(md, Profile::Text, 60);
        assert_eq!(
            out,
            "Один\n====\n\nДва\n---\n\n### Три\n\n\
             Текст акцент код и ссылка <https://example.com>.\n\n- пункт\n"
        );
        // длинный заголовок: подчёркивание во всю его ширину, но не шире терминала
        let out = render_md("# очень длинный заголовок\n", Profile::Text, 10);
        assert_eq!(out, "очень\nдлинный\nзаголовок\n=========\n");
    }

    #[test]
    fn plain_profile_keeps_attributes_but_no_color() {
        let out = render_md("# Заголовок\n\n`код`\n", Profile::Plain, 60);
        assert!(out.contains("\x1b[1mЗаголовок\x1b[0m"), "{out:?}");
        assert!(!out.contains("38;"), "цвета в Plain нет: {out:?}");
    }

    #[test]
    fn inline_formula_is_rendered_as_text() {
        // нарисованная формула — часть фразы: переносится по своим пробелам
        // (они стоят только у знаков операций), цвет кода не наследует
        assert_eq!(
            render_md("корни $x_1 + y_2$, а гипотенуза\n", Profile::Text, 14),
            "корни x₁ + y₂,\nа гипотенуза\n"
        );
        // пересекает строки абзаца — рисуется как одна формула
        assert_eq!(
            render_md("сумма $a +\nb$ здесь\n", Profile::Text, 60),
            "сумма a + b здесь\n"
        );
        // скобка и запятая при формулу не приклеиваются намертво: это текст
        assert_eq!(
            render_md("значение ($x + y$) равно\n", Profile::Text, 13),
            "значение (x +\ny) равно\n"
        );
        // пробелы и табы в формуле значат то же, что в TeX: ничего (кроме
        // окружения \text); повторные пробелы абзаца схлопываются
        assert_eq!(render_md("$a\tb$\n", Profile::Text, 60), "ab\n");
        assert_eq!(render_md("$a \\quad b$\n", Profile::Text, 60), "a b\n");
        assert_eq!(
            render_md("$x$ `y`\n", Profile::C256, 60),
            "x \x1b[38;5;179my\x1b[0m\n"
        );
        // внутри акцента — с его атрибутом
        assert_eq!(render_md("*$x$*\n", Profile::C256, 60), "\x1b[3mx\x1b[0m\n");
        // в клетке таблицы — той же ширины, что нарисованный текст
        assert_eq!(
            render_md("| $x^2$ |\n|---|\n| $y_1$ |\n", Profile::Text, 60),
            render_md("| x² |\n|---|\n| y₁ |\n", Profile::Text, 60)
        );
    }

    #[test]
    fn inline_formula_as_source_is_one_unbreakable_word() {
        // исходник формулы с пробелами переносится только целиком
        let src = |md: &str, width: usize| render_with(md, Profile::Text, width, MathMode::Source);
        assert_eq!(
            src("слово слово $a + b + c$ хвост\n", 17),
            "слово слово\n$a + b + c$ хвост\n"
        );
        // у края 120 колонок — то же: на следующую строку переходит вся формула
        // (109 + пробел + 11 клеток формулы = 121 — на одну клетку шире)
        let md = format!("{} $f(x) = yz$ хвост", "a".repeat(109));
        assert_eq!(
            src(&md, 120),
            format!("{}\n$f(x) = yz$ хвост\n", "a".repeat(109))
        );
        // формула длиннее ширины режется по клеткам — как сверхдлинное слово
        assert_eq!(src("$abcdefghijkl$\n", 10), "$abcdefghi\njkl$\n");
        assert_eq!(src("сумма $a +\nb$ здесь\n", 60), "сумма $a + b$ здесь\n");
        // в заголовке — то же слово (ширина меньше 8 поднимается до 8)
        assert_eq!(src("# сумма $x + y$\n", 11), "сумма\n$x + y$\n=======\n");
        assert_eq!(src("$a\tb$\n", 60), "$a b$\n");
        // формула — часть слова: запятая едет вместе с ней, без вставленного пробела
        assert_eq!(
            src("корни $x_1 + y_2$, а гипотенуза\n", 14),
            "корни\n$x_1 + y_2$, а\nгипотенуза\n"
        );
        assert_eq!(
            src("корни из $x + y$, далее текст\n", 13),
            "корни из\n$x + y$,\nдалее текст\n"
        );
        assert_eq!(
            src("см.$x$ и ещё слова здесь\n", 12),
            "см.$x$ и ещё\nслова здесь\n"
        );
        assert_eq!(
            src("значение ($x + y$) равно\n", 13),
            "значение\n($x + y$)\nравно\n"
        );
    }

    #[test]
    fn display_formula_is_a_centered_picture() {
        // выключная формула: картина построчно, целиком по центру свободной
        // ширины; пустая строка в блоке делит формулы
        let md = "до\n\n$$\n\\frac{a+b}{c}\n$$\n\nпосле\n";
        assert_eq!(
            render_md(md, Profile::Text, 20),
            "до\n\n       a + b\n      ───────\n         c\n\nпосле\n"
        );
        // забор ```math — тот же блок
        assert_eq!(
            render_md("```math\n\\sqrt{x + y}\n```\n", Profile::Text, 12),
            "    ─────\n  ╲╱x + y\n"
        );
        // шире терминала: одна строка, если влезает, — иначе исходник как есть
        let long = "$$\n\\alpha + \\beta + \\gamma\n$$\n";
        assert_eq!(render_md(long, Profile::Text, 10), "α + β + γ\n");
        assert_eq!(
            render_md(long, Profile::Text, 5),
            "\\alpha + \\beta + \\gamma\n"
        );
        // без переноса строк ширина не ограничена — всегда картина
        let no_wrap = render(
            &crate::parse_markdown("$$\n\\frac{aaaaaaaaaa}{bbbbbbbbbb}\n$$\n"),
            &RenderOpts {
                wrap: false,
                ..RenderOpts {
                    profile: Profile::Text,
                    width: 8,
                    wrap: true,
                    osc8: false,
                    math: MathMode::Render,
                    scripts: Scripts::Unicode,
                }
            },
        );
        assert_eq!(no_wrap, " aaaaaaaaaa\n────────────\n bbbbbbbbbb\n");
        // в пункте списка — по центру его ширины
        assert_eq!(
            render_md("- $$\n  \\frac{a}{b}\n  $$\n", Profile::Text, 14),
            "- \n       a\n      ───\n       b\n"
        );
    }

    /// Намеренное правило: выключная пара (`\[…\]`, `$$…$$`) с текстом
    /// рядом рисуется в строке, как инлайн-формула, — намерение автора
    /// понятно, и оставлять сырые `\[` … `\]` хуже, чем нарисовать строкой.
    #[test]
    fn display_pair_inside_paragraph_is_inline() {
        // гольдены: `\[ E = mc^2 \]` в абзаце → `E = mc²`; доллары — так же
        assert_eq!(
            render_md("до \\[ E = mc^2 \\] после\n", Profile::Text, 60),
            "до E = mc² после\n"
        );
        assert_eq!(
            render_md("до $$x^2$$ после\n", Profile::Text, 60),
            "до x² после\n"
        );
        assert_eq!(
            render_md("до $$ x^2 $$ после\n", Profile::Text, 60),
            "до x² после\n"
        );
        assert_eq!(
            render_md("до \\[\\frac{a}{b}\\] после\n", Profile::Text, 60),
            "до a/b после\n"
        );
        // переносится по своим пробелам, как обычный текст
        assert_eq!(
            render_md("до $$ a + b $$ после\n", Profile::Text, 9),
            "до a + b\nпосле\n"
        );
        // `\(` — строго: с пробелом это экранированные скобки в тексте
        assert_eq!(
            render_md("до \\( x \\) после\n", Profile::Text, 60),
            "до ( x ) после\n"
        );
        // ложная ссылка — текст
        assert_eq!(
            render_md("до \\[x\\](y) после\n", Profile::Text, 60),
            "до [x](y) после\n"
        );
        // в пункте, цитате, заголовке и клетке — тоже в строке
        assert_eq!(
            render_md("- до $$x^2$$ после\n- второй\n", Profile::Text, 40),
            "- до x² после\n- второй\n"
        );
        assert_eq!(
            render_md("> до $$x^2$$ после\n", Profile::Text, 40),
            "> до x² после\n"
        );
        assert_eq!(
            render_md("# заголовок $$x^2$$\n", Profile::Text, 40),
            "заголовок x²\n============\n"
        );
        assert_eq!(
            render_md("| $$x^2$$ |\n|---|\n", Profile::Text, 40),
            "x² \n"
        );
        // в режиме исходника — как было: одно неразрывное слово
        assert_eq!(
            render_with("до $$ x^2 $$ после\n", Profile::Text, 40, MathMode::Source),
            "до $$ x^2 $$ после\n"
        );
    }

    /// Абзац, где выключная пара одна, — блок-картинка по центру, даже если
    /// открывающая стоит не отдельной строкой и блоком её не увидел парсер.
    #[test]
    fn paragraph_of_one_display_formula_is_a_picture() {
        let picture = "         a\n        ───\n         b\n";
        assert_eq!(
            render_md("\\[ \\frac{a}{b}\n\\]\n", Profile::Text, 20),
            picture
        );
        assert_eq!(
            render_md("\\[\n\\frac{a}{b}\n\\]\n", Profile::Text, 20),
            picture
        );
        assert_eq!(
            render_md("\\[ E = mc^2\n\\]\n", Profile::Text, 40),
            "                E = mc²\n"
        );
        // в пункте и в цитате — по центру их ширины
        assert_eq!(
            render_md("- \\[ \\frac{a}{b}\n  \\]\n- b\n", Profile::Text, 20),
            "- \n          a\n         ───\n          b\n- b\n"
        );
        assert_eq!(
            render_md("> \\[ x\n> \\]\n", Profile::Text, 20),
            ">         x\n"
        );
        // с акцентом блок не положен: абзац остаётся абзацем
        assert_eq!(render_md("*$$x^2$$*\n", Profile::Text, 60), "x²\n");
    }

    #[test]
    fn formula_as_source_keeps_code_styles() {
        // исходник инлайн-формулы — в роли инлайн-кода
        let src = |md: &str| render_with(md, Profile::C256, 60, MathMode::Source);
        assert_eq!(
            src("$x$ `y`\n"),
            "\x1b[38;5;179m$x$\x1b[0m \x1b[38;5;179my\x1b[0m\n"
        );
        assert_eq!(
            src("*$x$*\n"),
            "\x1b[3;38;5;179m$x$\x1b[0m\n",
            "внутри акцента — с его атрибутом"
        );
        // блок — как код-блок без языка: серый, с отступом, без переноса
        let block = "$$\nx #1 `a` 'q' 42\n$$\n";
        assert_eq!(
            render_with(block, Profile::Text, 10, MathMode::Source),
            "    x #1 `a` 'q' 42\n"
        );
        assert_eq!(src(block), "    \x1b[38;5;245mx #1 `a` 'q' 42\x1b[0m\n");
        // нарисованный блок — без цвета кода
        assert_eq!(
            render_md("$$\nx = 1\n$$\n", Profile::C256, 60),
            " ".repeat(27) + "x = 1\n"
        );
        // неизвестный язык по-прежнему подсвечивается универсально
        assert_eq!(
            render_md("```xml\nx = 42\n```\n", Profile::C256, 60),
            "    \x1b[38;5;245mx = \x1b[38;5;81m42\x1b[0m\n"
        );
    }

    #[test]
    fn index_without_glyph_falls_back_to_notation() {
        // умный режим: глиф есть — знак, нет — запись; в одной строке абзаца
        assert_eq!(
            render_md(
                "длина $w^{q}$, ширина $b_1$, высота $y_i$\n",
                Profile::Text,
                60
            ),
            "длина w^q, ширина b₁, высота yᵢ\n"
        );
        // без глифов выключная формула ставит степень над базой
        assert_eq!(
            render_md("$$\nw^{q}\n$$\n", Profile::Text, 12),
            "      q\n    w\n"
        );
    }

    #[test]
    fn ascii_indices_in_a_document() {
        // `--ascii-indices`: степени и индексы записью — в строке абзаца
        let md = "корни $x_1 + y_2$, $w^{q}$ и набор $x²$\n";
        assert_eq!(
            render_scripts(md, Profile::Text, 60, Scripts::Ascii, MathMode::Render),
            "корни x_1 + y_2, w^q и набор x²\n"
        );
        // выключная формула остаётся картинкой: степень над базой, индекс под ней
        let block = "$$\nx_i^2 + b_1\n$$\n";
        assert_eq!(
            render_scripts(block, Profile::Text, 14, Scripts::Ascii, MathMode::Render),
            "    2\n  x   + b\n    i     1\n"
        );
        assert_eq!(
            render_scripts(block, Profile::Text, 14, Scripts::Unicode, MathMode::Render),
            "   xᵢ² + b₁\n"
        );
        // исходник — он и есть исходник: флаг его не меняет
        let md = "корни $x_1 + y_2$\n";
        assert_eq!(
            render_scripts(md, Profile::Text, 60, Scripts::Ascii, MathMode::Source),
            render_with(md, Profile::Text, 60, MathMode::Source)
        );
    }

    #[test]
    fn bracket_math_in_a_document() {
        // \(…\) — как $…$: строка абзаца, переносится по своим пробелам
        assert_eq!(
            render_md("корни \\(x_1 + y_2\\), а\n", Profile::Text, 14),
            "корни x₁ + y₂,\nа\n"
        );
        // \[…\] всей строкой — блок-картинка, с текстом рядом — строкой
        assert_eq!(
            render_md("\\[\\frac{a}{b}\\]\n", Profile::Text, 20),
            "         a\n        ───\n         b\n"
        );
        assert_eq!(
            render_md("до \\[\\frac{a}{b}\\] после\n", Profile::Text, 20),
            "до a/b после\n"
        );
        // в заголовке — строкой
        assert_eq!(
            render_md("# \\[\\frac{a}{b}\\]\n", Profile::Text, 60),
            "a/b\n===\n"
        );
        // исходник — как у долларовых формул, в роли инлайн-кода
        assert_eq!(
            render_with("\\(x\\)\n", Profile::C256, 60, MathMode::Source),
            "\x1b[38;5;179m\\(x\\)\x1b[0m\n"
        );
        // что формулой не считается — обычный текст
        assert_eq!(
            render_md("\\( x\\) и \\[x\\](y)\n", Profile::Text, 60),
            "( x) и [x](y)\n"
        );
    }
}
