//! Терминальный рендер (md2ansi): HTML парсера → события → блоки →
//! раскладка с переносом по ширине терминала → ANSI. Фаза 1 строит блоки,
//! фаза 2 рендерит с учётом профиля цвета, OSC 8 и ширины.

use crate::ansi::{osc8_open, sgr_open, Profile, Style, OSC8_CLOSE, RESET};
use crate::highlight::{self, Highlighter};
use crate::html_events::{tokenize, Ev, Tag};
use crate::math::{self, MathMode, Scripts};
use crate::mermaid::{self, MermaidMode, Pc};
use crate::width::{char_width, str_width};

#[derive(Clone, Copy, PartialEq)]
enum Align {
    Left,
    Center,
    Right,
}

/// передача рисунков терминалу
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Graphics {
    /// знаками: линии или точки суб-сетки (Брайль) на цветных профилях
    None,
    /// суб-пиксельная картинка, текст поверх; `cell` — размер клетки
    /// в пикселях, его отчечивает терминал
    Image { cell: (u16, u16), proto: ImageProto },
    /// живой экран (TUI): заполнители U+10EEEE в клетках картинки;
    /// протокол понимает kitty и родственные. `bg` — фон терминала,
    /// им залита картинка (запрашивается у терминала)
    Placeholders { cell: (u16, u16), bg: (u8, u8, u8) },
}

/// терминал, где картинки умеют ложиться под текст: graphics protocol
/// kitty и родственные. iTerm2 умеет картинки (OSC 1337), но они там —
/// содержимое строк, а не слой под текстом
pub fn image_terminal() -> bool {
    std::env::var_os("KITTY_WINDOW_ID").is_some()
        || std::env::var_os("GHOSTTY_RESOURCES_DIR").is_some()
        || std::env::var_os("WEZTERM_EXECUTABLE").is_some()
        || std::env::var("TERM")
            .map(|t| t.contains("kitty"))
            .unwrap_or(false)
}

/// терминал, понимающий заполнители: kitty и ghostty; wezterm — мимо:
/// его поддержка заполнителей неполная
pub fn placeholders_terminal() -> bool {
    std::env::var_os("KITTY_WINDOW_ID").is_some()
        || std::env::var_os("GHOSTTY_RESOURCES_DIR").is_some()
        || std::env::var("TERM")
            .map(|t| t.contains("kitty"))
            .unwrap_or(false)
}

/// режим передачи рисунков: auto — по способностям терминала; image —
/// требовать; none — выключить до автоопределения (никаких запросов
/// метрики терминал не уходит)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GraphicsMode {
    Auto,
    Image,
    None,
}

impl GraphicsMode {
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "auto" => Some(Self::Auto),
            "image" => Some(Self::Image),
            "none" => Some(Self::None),
            _ => None,
        }
    }
}

/// протокол передачи картинок: оба — чужие спецификации, мы — отправитель
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImageProto {
    /// graphics protocol: APC-последовательности `ESC _ G …` — kitty
    /// и родственные; сырые пиксели RGBA
    EscG,
    /// inline images iTerm2: `OSC 1337 ; File = …` — iTerm2 и родственные;
    /// картинка файлом, для нас — PNG
    Osc1337,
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
    /// диаграммы mermaid: нарисованные или исходник
    pub mermaid: MermaidMode,
    /// степени и индексы: знаками Unicode, где они есть, или всегда `^` и `_`
    pub scripts: Scripts,
    /// как рисовать диаграммы
    pub graphics: Graphics,
}

/// фон терминала, на который рассчитаны рисунки пикселями, пока он не
/// известен: типичный тёмный. На чистом чёрном линии выйдут чуть ярче
/// задуманного — это лучше, чем исчезнуть на чуть более светлом
const BACKGROUND: (u8, u8, u8) = (24, 24, 24);

#[derive(Clone, Debug)]
struct Run {
    text: String,
    st: Style,
    link: Option<String>,
    /// жёсткий перенос (<br />)
    br: bool,
    /// формула ($…$) показана исходником: одно слово, перенос внутри запрещён
    math: bool,
    /// инлайн-код: пробелы — содержимое кода, слово они не делят
    code: bool,
}

enum Block {
    Head(u8, Vec<Run>),
    Para(Vec<Run>),
    /// код-блок; с языком `math` — блок формулы, с `mermaid` — диаграмма
    /// (картинка или исходник)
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
    // начало метки каждой открытой ссылки: на закрытии адрес сравнивается со
    // всей видимой меткой, а не с её последним словом
    let mut link_marks: Vec<usize> = Vec::new();
    // глубина инлайн-кода: прогоны внутри — дословные, пробелы не делят слова
    let mut code_depth = 0usize;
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
                math: false,
                code: code_depth > 0,
            }
        }};
    }

    for ev in evs {
        match ev {
            Ev::Text(t) => {
                // whitespace-only текст на блочном уровне — разделитель блоков;
                // внутри код-спана пробелы — содержимое, они не разделитель
                if pending.is_empty()
                    && style_stack.is_empty()
                    && link_stack.is_empty()
                    && code_depth == 0
                    && t.bytes().all(|c| c == b'\n' || c == b' ' || c == b'\t')
                {
                    continue;
                }
                // таб в бегущем тексте — обычный пробел (сырой таб в выводе
                // рвал бы расчёт ширины; в кодовых блоках он раскрывается при рендере)
                let t = &t.replace('\t', " ");
                let mut base = cur_runs!();
                if !t.trim().is_empty() || !pending.is_empty() || code_depth > 0 {
                    // мягкий перенос внутри абзаца — просто текст с \n
                    base.text = t.clone();
                    pending.push(base);
                }
            }
            Ev::Start(tag, attrs) => match tag {
                Tag::Hr => {
                    // компактный пункт: закрывающего </p> у абзаца нет, и без
                    // сброса pending черта печаталась бы перед его текстом
                    flush_pending_para(&mut pending, &mut stack);
                    push_block(&mut stack, Block::Rule);
                }
                Tag::Strong => style_stack.push(Style::default().with_bold()),
                Tag::Em => style_stack.push(Style::default().with_italic()),
                Tag::Del => style_stack.push(Style {
                    strike: true,
                    ..Style::default()
                }),
                Tag::Code => {
                    style_stack.push(Style::code_span());
                    code_depth += 1;
                }
                Tag::A => {
                    style_stack.push(Style::link());
                    link_stack.push(attrs.href.clone().unwrap_or_default());
                    link_marks.push(pending.len());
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
                Tag::H(_) => {
                    // компактный пункт: текст абзаца не должен вливаться в
                    // следующий заголовок — pending закрывается в текущем фрейме
                    flush_pending_para(&mut pending, &mut stack);
                }
                Tag::P | Tag::Th | Tag::Td => {}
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
                Tag::Strong | Tag::Em | Tag::Del => {
                    style_stack.pop();
                }
                Tag::Code => {
                    style_stack.pop();
                    code_depth -= 1;
                }
                Tag::A => {
                    style_stack.pop();
                    let href = link_stack.pop().unwrap_or_default();
                    let mark = link_marks.pop().unwrap_or(pending.len());
                    // пустая метка: адрес сам становится текстом ссылки
                    if pending[mark..].iter().all(|r| r.text.is_empty()) {
                        pending.push(Run {
                            text: href.clone(),
                            st: Style::link(),
                            link: Some(href.clone()),
                            br: false,
                            math: false,
                            code: false,
                        });
                    }
                    // подсказка адреса — отдельный прогон после метки. Сравнение
                    // со всей видимой меткой (а не с последним словом): иначе
                    // [foo bar](bar) терял подсказку. Живой гиперссылке (OSC 8)
                    // подсказка не нужна, как и автоссылке на самое себя;
                    // mailto-префикс адрес «другим» не делает
                    if !(opts.osc8 && !opts.profile.is_plain()) {
                        let label: String =
                            pending[mark..].iter().map(|r| r.text.as_str()).collect();
                        if href != label && href != format!("mailto:{label}") {
                            pending.push(Run {
                                text: if opts.profile.is_plain() {
                                    format!(" <{href}>")
                                } else {
                                    format!(" ({href})")
                                },
                                st: Style::default().with_dim(),
                                link: None,
                                br: false,
                                math: false,
                                code: false,
                            });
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
                // и во всём бегущем тексте, — пробел; мягкий перенос строки —
                // тоже пробел: в показе исходника он ничего не разделяет.
                // В рисовании перенос сохраняется до лексера, чтобы «%»
                // съедал только свою физическую строку
                base.st = merge_style(base.st, Style::code_span());
                base.text = crate::inline::softbreaks_to_spaces(&text.replace('\t', " "));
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
        bg: over.bg.or(base.bg),
    }
}

/// остаётся ли от стиля `from` что-то, чего не задаёт следующий — цвет
/// текста или фона, атрибут: тогда перед новым нужен RESET
fn carries_over(from: Style, to: Style, profile: Profile) -> bool {
    let colour = !profile.is_plain()
        && ((from.color.is_some() && to.color.is_none()) || (from.bg.is_some() && to.bg.is_none()));
    colour
        || (from.bold && !to.bold)
        || (from.italic && !to.italic)
        || (from.dim && !to.dim)
        || (from.underline && !to.underline)
        || (from.strike && !to.strike)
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
                    br: false,
                    math: false,
                    code: false,
                });
                decorated.extend_from_slice(runs);
                &decorated
            } else {
                runs
            };
            let width = width_of(opts, indent);
            let lines = wrap_runs(runs, width);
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
            let lines = wrap_runs(runs, width_of(opts, indent));
            for l in lines {
                emit_line(out, &l, base, opts, indent);
            }
        }
        Block::Code { lang, text }
            if opts.math == MathMode::Render && lang.as_deref() == Some("math") =>
        {
            render_formula(text, opts, base, indent, out)
        }
        Block::Code { lang, text }
            if opts.mermaid == MermaidMode::Render && lang.as_deref() == Some("mermaid") =>
        {
            // graphics protocol: суб-пиксельная картинка с прозрачным фоном,
            // текст поверх; не вышло — точки или линии, как раньше;
            // не нарисовалась — исходник, как у любого блока кода
            let mut shown = false;
            match opts.graphics {
                Graphics::Image { cell, proto } => {
                    if let Some(img) =
                        mermaid::image(text, width_of(opts, indent), cell, BACKGROUND)
                    {
                        render_pixel_picture(&img, proto, cell, opts, base, indent, out);
                        shown = true;
                    }
                }
                Graphics::Placeholders { cell, bg } => {
                    if let Some(pic) = mermaid::placeholders(text, width_of(opts, indent), cell, bg)
                    {
                        // передача картинки — отдельной строкой вывода: кадр
                        // TUI шлёт её независимо от того, видна ли схема
                        out.push_str(&pic.tx);
                        out.push('\n');
                        render_placeholder_picture(&pic, opts, base, indent, out);
                        shown = true;
                    }
                }
                Graphics::None => {}
            }
            if !shown {
                let picture = match opts.profile {
                    Profile::TrueColor | Profile::C256 => {
                        mermaid::paint(text, width_of(opts, indent), BACKGROUND)
                    }
                    _ => mermaid::display(text, width_of(opts, indent)),
                };
                match picture {
                    Some(picture) => render_picture(&picture, opts, base, indent, out),
                    None => render_code(lang, text, opts, base, indent, out),
                }
            }
        }
        Block::Code { lang, text } => render_code(lang, text, opts, base, indent, out),
        Block::Quote(blocks) => {
            // внутренний рендер в буфере с физическим полем «ширина − отступ − 2»,
            // затем префикс «│ ». Именно поле, а не width_of: без переноса тот
            // возвращает «бесконечную» ширину, и разделитель цитаты получал
            // её же за вычетом двух клеток — «─».repeat от такого числа ронял
            // процесс. Перенос передаётся как есть: абзацы без --no-wrap и
            // дальше переносятся, с ним — не переносятся
            let inner_opts = RenderOpts {
                graphics: Graphics::None,
                width: opts.width.saturating_sub(indent).saturating_sub(2),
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
                // пустой пункт (блоков нет): маркер печатается сам — иначе
                // пункт нумерованного списка исчезал из нумерации
                if it.blocks.is_empty() {
                    let mut marker = marker_line.trim_end().to_string();
                    if !marker_sgr.is_empty() {
                        marker = format!("{marker_sgr}{marker}{RESET}");
                    }
                    out.push_str(&marker);
                    out.push('\n');
                    if loose && idx + 1 < items.len() {
                        out.push('\n');
                    }
                    continue;
                }
                // первый абзац — сразу после маркера; блоки внутри пункта
                // разделяются переводом строки, последний — без него
                let last_idx = it.blocks.len().saturating_sub(1);
                for (bi, blk) in it.blocks.iter().enumerate() {
                    match blk {
                        Block::Para(runs) if bi == 0 => {
                            let cont = indent + mw;
                            let lines = wrap_runs(runs, width_of(opts, cont));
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
                            // выключной формуле и диаграмме нужна отбивка
                            // и от первой строки пункта
                            let picture = match blk {
                                Block::Code { lang, .. } => match lang.as_deref() {
                                    Some("math") => opts.math == MathMode::Render,
                                    Some("mermaid") => opts.mermaid == MermaidMode::Render,
                                    _ => false,
                                },
                                _ => false,
                            };
                            if bi == 1 && picture {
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
    // уместить в ширину: сжимаем самые широкие колонки. Рамке нужно n+1
    // вертикалей и по пробелу с обеих сторон каждой колонки (2n), в текстовом
    // профиле — только пробелы между колонками (n−1 пар)
    let avail = width_of(opts, indent).saturating_sub(if opts.profile.is_plain() {
        2 * (ncols - 1)
    } else {
        3 * ncols + 1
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
        let lines = wrap_runs(runs, w);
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

/// Блок кода: код не переносится никогда; табы раскрываются до 4-колоночных
/// стопов (как их понимает парсер), чтобы раскладка не зависела от настроек
/// терминала или просмотрщика
fn render_code(
    lang: &Option<String>,
    text: &str,
    opts: &RenderOpts,
    base: Style,
    indent: usize,
    out: &mut String,
) {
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
                        br: false,
                        math: false,
                        code: false,
                    })
                    .collect();
                emit_line_into(out, &runs, st, opts);
            }
            None => push_text(out, &expanded, &st, opts),
        }
        out.push('\n');
    }
}

/// Выключная формула: картина построчно, целиком по центру свободной ширины
/// (каждую строку по её ширине не центрируем — картина съедет).
fn render_formula(text: &str, opts: &RenderOpts, base: Style, indent: usize, out: &mut String) {
    let lines = math::display(text, width_of(opts, indent), opts.scripts);
    let w = lines.iter().map(|l| str_width(l)).max().unwrap_or(0);
    let lead = lead_of(opts, indent, w);
    for l in &lines {
        if l.is_empty() {
            out.push('\n');
        } else {
            push_styled(out, l, &base, opts, lead);
        }
    }
}

/// картинка graphics protocol + строки текста поверх неё. Картинка
/// ставится у курсора (`C=1` — курсор не двигается) с отступом `lead`,
/// строки текста ложатся в те же клетки
fn render_pixel_picture(
    img: &mermaid::PixelImage,
    proto: ImageProto,
    cell: (u16, u16),
    opts: &RenderOpts,
    base: Style,
    indent: usize,
    out: &mut String,
) {
    let lead = lead_of(opts, indent, img.cols);
    out.push_str(&" ".repeat(lead));
    // смещение обрезки: целые клетки — движением курсора, добивка до клетки
    // — смещениями самого протокола (у graphics protocol они обязаны быть
    // меньше клетки, большее терминал молча теряет; у OSC 1337 их нет
    // вовсе). Курсор запоминается до сдвига и возвращается после картинки:
    // позиция текста известна без опоры на поведение терминала
    let (cells_x, cells_y) = (img.dx / usize::from(cell.0), img.dy / usize::from(cell.1));
    let (rest_x, rest_y) = (img.dx % usize::from(cell.0), img.dy % usize::from(cell.1));
    out.push_str("\x1b7");
    out.push_str(&" ".repeat(cells_x));
    if cells_y > 0 {
        out.push_str(&format!("\x1b[{cells_y}B"));
    }
    match proto {
        ImageProto::EscG => apc_image(img.px_w, img.px_h, rest_x, rest_y, &img.rgba, out),
        ImageProto::Osc1337 => iterm_file(img.px_w, img.px_h, &img.rgba, out),
    }
    out.push_str("\x1b8");
    for (k, line) in img.rows.iter().enumerate() {
        if line.is_empty() {
            out.push('\n');
            continue;
        }
        if k > 0 {
            out.push_str(&" ".repeat(lead));
        }
        let runs: Vec<Run> = line
            .iter()
            .map(|(st, text)| Run {
                text: text.clone(),
                st: *st,
                link: None,
                br: false,
                math: false,
                code: false,
            })
            .collect();
        emit_line_into(out, &runs, base, opts);
        out.push('\n');
    }
}

/// inline images iTerm2: картинка файлом (PNG) в base64; `size` — размер
/// файла, ширина и высота — в пикселях, прозрачность сохраняется
fn iterm_file(w: usize, h: usize, rgba: &[u8], out: &mut String) {
    let png = crate::png::encode(w as u32, h as u32, rgba);
    let payload = crate::png::base64(&png);
    out.push_str(&format!(
        "\x1b]1337;File=inline=1;size={};width={w}px;height={h}px;preserveAspectRatio=0:{payload}\x07",
        png.len()
    ));
}

/// картинка живого экрана: знаки текста стилями профиля, клетки без знаков —
/// заполнители U+10EEEE с диакритиками ряда/колонки (1-based) и fg =
/// идентификатор картинки. Кадр TUI пишет строки как есть, терминал рисует
/// фрагменты в клетках
fn render_placeholder_picture(
    pic: &mermaid::PlaceholderPicture,
    opts: &RenderOpts,
    base: Style,
    indent: usize,
    out: &mut String,
) {
    let cols = pic.rows.iter().map(Vec::len).max().unwrap_or(0);
    let lead = " ".repeat(lead_of(opts, indent, cols));
    let (ir, ig, ib) = ((pic.id >> 16) as u8, (pic.id >> 8) as u8, pic.id as u8);
    let fg = format!("\x1b[38;2;{ir};{ig};{ib}m");
    for row in pic.rows.iter() {
        if row.iter().all(|c| matches!(c, Pc::Blank)) {
            out.push('\n');
            continue;
        }
        // строка передачи уже завершена переводом: отступ — у каждой непустой
        // строки, включая первую (иначе первая строка прижималась к краю,
        // а в списке уезжала влево от остальных)
        out.push_str(&lead);
        let mut i = 0;
        while i < row.len() {
            match &row[i] {
                Pc::Blank => {
                    out.push(' ');
                    i += 1;
                }
                // правая половина широкого глифа: клетка уже занята,
                // любой напечатанный знак сдвинул бы хвост строки
                Pc::Ghost => {
                    i += 1;
                }
                Pc::Ph { .. } => {
                    out.push_str(&fg);
                    while let Some(Pc::Ph { img_row, img_col }) = row.get(i) {
                        // диакритики: ряд, затем колонка — 1-based
                        debug_assert!(
                            diacritic_joins(*img_row) && diacritic_joins(*img_col),
                            "номер заполнителя не приклеится к нему: ({img_row}, {img_col})"
                        );
                        out.push('\u{10EEEE}');
                        out.push(diacritic(*img_row));
                        out.push(diacritic(*img_col));
                        i += 1;
                    }
                    out.push_str("\x1b[39m");
                }
                Pc::Sign(st, text) => {
                    let st = merge_style(base, *st);
                    out.push_str(&sgr_open(&st, opts.profile));
                    out.push_str(text);
                    out.push_str(RESET);
                    i += 1;
                }
            }
        }
        out.push('\n');
    }
}

/// диакритика номера ряда/колонки картинки: таблица из kitty
/// (rowcolumn-diacritics.c), номера 1-based
pub(crate) fn diacritic(n: usize) -> char {
    match n {
        1 => '\u{0305}',
        2 => '\u{0306}',
        3 => '\u{030e}',
        4 => '\u{030f}',
        5 => '\u{0311}',
        6 => '\u{0313}',
        7 => '\u{033e}',
        8 => '\u{033f}',
        9 => '\u{0340}',
        10 => '\u{0347}',
        11 => '\u{034b}',
        12 => '\u{034c}',
        13 => '\u{034d}',
        14 => '\u{0351}',
        15 => '\u{0352}',
        16 => '\u{0353}',
        17 => '\u{0358}',
        18 => '\u{035c}',
        19 => '\u{0364}',
        20 => '\u{0365}',
        21 => '\u{0366}',
        22 => '\u{0367}',
        23 => '\u{0368}',
        24 => '\u{0369}',
        25 => '\u{036a}',
        26 => '\u{036b}',
        27 => '\u{036c}',
        28 => '\u{036d}',
        29 => '\u{036e}',
        30 => '\u{036f}',
        31 => '\u{0370}',
        32 => '\u{0484}',
        33 => '\u{0485}',
        34 => '\u{0486}',
        35 => '\u{0487}',
        36 => '\u{0488}',
        37 => '\u{0593}',
        38 => '\u{0594}',
        39 => '\u{0595}',
        40 => '\u{0596}',
        41 => '\u{0598}',
        42 => '\u{0599}',
        43 => '\u{059a}',
        44 => '\u{059d}',
        45 => '\u{059e}',
        46 => '\u{059f}',
        47 => '\u{05a0}',
        48 => '\u{05a1}',
        49 => '\u{05a2}',
        50 => '\u{05a9}',
        51 => '\u{05aa}',
        52 => '\u{05ac}',
        53 => '\u{05ad}',
        54 => '\u{05b0}',
        55 => '\u{05c5}',
        56 => '\u{0611}',
        57 => '\u{0612}',
        58 => '\u{0613}',
        59 => '\u{0614}',
        60 => '\u{0615}',
        61 => '\u{0616}',
        62 => '\u{0617}',
        63 => '\u{0618}',
        64 => '\u{0658}',
        65 => '\u{0659}',
        66 => '\u{065a}',
        67 => '\u{065b}',
        68 => '\u{065c}',
        69 => '\u{065e}',
        70 => '\u{065f}',
        71 => '\u{06d7}',
        72 => '\u{06d8}',
        73 => '\u{06d9}',
        74 => '\u{06da}',
        75 => '\u{06db}',
        76 => '\u{06dc}',
        77 => '\u{06dd}',
        78 => '\u{06e0}',
        79 => '\u{06e1}',
        80 => '\u{06e2}',
        81 => '\u{06e3}',
        82 => '\u{06e5}',
        83 => '\u{06e8}',
        84 => '\u{06e9}',
        85 => '\u{06ec}',
        86 => '\u{06ed}',
        87 => '\u{0731}',
        88 => '\u{0733}',
        89 => '\u{0734}',
        90 => '\u{0736}',
        91 => '\u{0737}',
        92 => '\u{073b}',
        93 => '\u{073e}',
        94 => '\u{0740}',
        95 => '\u{0741}',
        96 => '\u{0742}',
        97 => '\u{0744}',
        98 => '\u{0746}',
        99 => '\u{0748}',
        100 => '\u{074a}',
        101 => '\u{074b}',
        102 => '\u{07ec}',
        103 => '\u{07ed}',
        104 => '\u{07ee}',
        105 => '\u{07ef}',
        106 => '\u{07f0}',
        107 => '\u{07f1}',
        108 => '\u{07f2}',
        109 => '\u{07f4}',
        110 => '\u{0817}',
        111 => '\u{0818}',
        112 => '\u{0819}',
        113 => '\u{081a}',
        114 => '\u{081c}',
        115 => '\u{081d}',
        116 => '\u{081e}',
        117 => '\u{081f}',
        118 => '\u{0820}',
        119 => '\u{0821}',
        120 => '\u{0822}',
        121 => '\u{0823}',
        122 => '\u{0824}',
        123 => '\u{0826}',
        124 => '\u{0827}',
        125 => '\u{0828}',
        126 => '\u{082a}',
        127 => '\u{082b}',
        128 => '\u{082c}',
        129 => '\u{082d}',
        130 => '\u{082e}',
        131 => '\u{0952}',
        132 => '\u{0954}',
        133 => '\u{0955}',
        134 => '\u{0f83}',
        135 => '\u{0f84}',
        136 => '\u{0f87}',
        137 => '\u{0f88}',
        138 => '\u{135e}',
        139 => '\u{135f}',
        140 => '\u{1360}',
        141 => '\u{17de}',
        142 => '\u{193b}',
        143 => '\u{1a18}',
        144 => '\u{1a76}',
        145 => '\u{1a77}',
        146 => '\u{1a78}',
        147 => '\u{1a79}',
        148 => '\u{1a7a}',
        149 => '\u{1a7b}',
        150 => '\u{1a7c}',
        151 => '\u{1a7d}',
        152 => '\u{1b6c}',
        153 => '\u{1b6e}',
        154 => '\u{1b6f}',
        155 => '\u{1b70}',
        156 => '\u{1b71}',
        157 => '\u{1b72}',
        158 => '\u{1b73}',
        159 => '\u{1b74}',
        160 => '\u{1cd1}',
        161 => '\u{1cd2}',
        162 => '\u{1cd3}',
        163 => '\u{1cdb}',
        164 => '\u{1cdc}',
        165 => '\u{1ce1}',
        166 => '\u{1dc1}',
        167 => '\u{1dc2}',
        168 => '\u{1dc4}',
        169 => '\u{1dc5}',
        170 => '\u{1dc6}',
        171 => '\u{1dc7}',
        172 => '\u{1dc8}',
        173 => '\u{1dc9}',
        174 => '\u{1dca}',
        175 => '\u{1dcc}',
        176 => '\u{1dcd}',
        177 => '\u{1dd2}',
        178 => '\u{1dd3}',
        179 => '\u{1dd4}',
        180 => '\u{1dd5}',
        181 => '\u{1dd6}',
        182 => '\u{1dd7}',
        183 => '\u{1dd8}',
        184 => '\u{1dd9}',
        185 => '\u{1dda}',
        186 => '\u{1ddb}',
        187 => '\u{1ddc}',
        188 => '\u{1ddd}',
        189 => '\u{1dde}',
        190 => '\u{1ddf}',
        191 => '\u{1de0}',
        192 => '\u{1de1}',
        193 => '\u{1de2}',
        194 => '\u{1de3}',
        195 => '\u{1de4}',
        196 => '\u{1de5}',
        197 => '\u{1de6}',
        198 => '\u{1de7}',
        199 => '\u{1dff}',
        200 => '\u{20d1}',
        201 => '\u{20d2}',
        202 => '\u{20d5}',
        203 => '\u{20d6}',
        204 => '\u{20d7}',
        205 => '\u{20d8}',
        206 => '\u{20dc}',
        207 => '\u{20dd}',
        208 => '\u{20e2}',
        209 => '\u{20e8}',
        210 => '\u{20ea}',
        211 => '\u{20f1}',
        212 => '\u{2cf0}',
        213 => '\u{2cf1}',
        214 => '\u{2cf2}',
        215 => '\u{2de1}',
        216 => '\u{2de2}',
        217 => '\u{2de3}',
        218 => '\u{2de4}',
        219 => '\u{2de5}',
        220 => '\u{2de6}',
        221 => '\u{2de7}',
        222 => '\u{2de8}',
        223 => '\u{2de9}',
        224 => '\u{2dea}',
        225 => '\u{2deb}',
        226 => '\u{2dec}',
        227 => '\u{2ded}',
        228 => '\u{2dee}',
        229 => '\u{2def}',
        230 => '\u{2df0}',
        231 => '\u{2df1}',
        232 => '\u{2df2}',
        233 => '\u{2df3}',
        234 => '\u{2df4}',
        235 => '\u{2df5}',
        236 => '\u{2df6}',
        237 => '\u{2df7}',
        238 => '\u{2df8}',
        239 => '\u{2df9}',
        240 => '\u{2dfa}',
        241 => '\u{2dfb}',
        242 => '\u{2dfc}',
        243 => '\u{2dfd}',
        244 => '\u{2dfe}',
        245 => '\u{2dff}',
        246 => '\u{2e00}',
        247 => '\u{a670}',
        248 => '\u{a67d}',
        249 => '\u{a67e}',
        250 => '\u{a6f1}',
        251 => '\u{a6f2}',
        252 => '\u{a8e1}',
        253 => '\u{a8e2}',
        254 => '\u{a8e3}',
        255 => '\u{a8e4}',
        256 => '\u{a8e5}',
        257 => '\u{a8e6}',
        258 => '\u{a8e7}',
        259 => '\u{a8e8}',
        260 => '\u{a8e9}',
        261 => '\u{a8ea}',
        262 => '\u{a8eb}',
        263 => '\u{a8ec}',
        264 => '\u{a8ed}',
        265 => '\u{a8ee}',
        266 => '\u{a8ef}',
        267 => '\u{a8f0}',
        268 => '\u{a8f1}',
        269 => '\u{a8f2}',
        270 => '\u{aab1}',
        271 => '\u{aab3}',
        272 => '\u{aab4}',
        273 => '\u{aab8}',
        274 => '\u{aab9}',
        275 => '\u{aabf}',
        276 => '\u{aac0}',
        277 => '\u{aac2}',
        278 => '\u{fe21}',
        279 => '\u{fe22}',
        280 => '\u{fe23}',
        281 => '\u{fe24}',
        282 => '\u{fe25}',
        283 => '\u{fe26}',
        284 => '\u{fe27}',
        285 => '\u{10a10}',
        286 => '\u{10a39}',
        287 => '\u{1d186}',
        288 => '\u{1d187}',
        289 => '\u{1d188}',
        290 => '\u{1d189}',
        291 => '\u{1d18a}',
        292 => '\u{1d1ab}',
        293 => '\u{1d1ac}',
        294 => '\u{1d1ad}',
        295 => '\u{1d1ae}',
        296 => '\u{1d243}',
        297 => '\u{1d244}',
        298 => '\u{1d245}',
        _ => '\u{0305}',
    }
}

/// номера диакритик, не приклеивающиеся к заполнителю: kitty строит клетку
/// по графемной сегментации (GCB = Extend и нулевая ширина), а в её таблице
/// есть не-комбинирующие кодпоинты — буквы и несоставные знаки. U+1D1AE,
/// U+1D245 — не Extend; U+06DD — Prepend; U+1CE1 — SpacingMark
pub(crate) const DIACRITICS: usize = 298;
pub(crate) const UNJOINABLE: &[usize] = &[
    31, 77, 82, 84, 101, 109, 113, 122, 125, 130, 137, 140, 141, 151, 159, 162, 165, 211, 214, 246,
    249, 251, 269, 270, 274, 276, 277, 285, 295, 298,
];

/// Приклеится ли диакритика номера `n` к заполнителю: только тогда номер
/// годится в сетке картинки. Негодные номера сетка обходит (пустыми
/// полосами картинки), см. `mermaid::layout`
pub(crate) fn diacritic_joins(n: usize) -> bool {
    (1..=DIACRITICS).contains(&n) && !UNJOINABLE.contains(&n)
}
/// graphics protocol терминала (APC-последовательности `ESC _ G …`): RGBA
/// сжат zlib (`o=z`) и передаётся чанками base64 не больше 4096 байтов,
/// средние чанки с `m=1`, последний с `m=0`
fn apc_image(w: usize, h: usize, dx: usize, dy: usize, rgba: &[u8], out: &mut String) {
    // пиксели сжаты (`o=z` — zlib-поток энкодера `deflate`): сырой RGBA —
    // мегабайты base64 на схему, а канва — сплошные повторы фона
    let payload = crate::png::base64(&crate::deflate::zlib(rgba));
    let head = format!("\x1b_Gf=32,s={w},v={h},X={dx},Y={dy},o=z,a=T,C=1,z=-1,q=2,");
    chunked(out, head, &payload);
}

/// payload кусками не больше 4096 байтов base64: голова открывает команду,
/// средние куски с `m=1`, последний с `m=0`
pub(crate) fn chunked(out: &mut String, head: String, payload: &str) {
    let mut rest = payload;
    let mut first = true;
    while !rest.is_empty() {
        let take = rest.len().min(4096);
        let (a, b) = rest.split_at(take);
        let last = b.is_empty();
        if first {
            out.push_str(&head);
            out.push_str(&format!("m={};", usize::from(!last)));
            first = false;
        } else {
            out.push_str(&format!("\x1b_Gm={};", usize::from(!last)));
        }
        out.push_str(a);
        out.push_str("\x1b\\");
        rest = b;
    }
}

/// нарисованная диаграмма: построчно, целиком по центру свободной ширины —
/// как выключная формула; отрезки несут свои стили
fn render_picture(
    picture: &[Vec<(Style, String)>],
    opts: &RenderOpts,
    base: Style,
    indent: usize,
    out: &mut String,
) {
    let w = picture
        .iter()
        .map(|line| line.iter().map(|(_, t)| str_width(t)).sum::<usize>())
        .max()
        .unwrap_or(0);
    let lead = lead_of(opts, indent, w);
    for line in picture {
        if line.is_empty() {
            out.push('\n');
            continue;
        }
        out.push_str(&" ".repeat(lead));
        let runs: Vec<Run> = line
            .iter()
            .map(|(st, text)| Run {
                text: text.clone(),
                st: *st,
                link: None,
                br: false,
                math: false,
                code: false,
            })
            .collect();
        emit_line_into(out, &runs, base, opts);
        out.push('\n');
    }
}

/// отступ картинки шириной `w`: по центру свободной ширины
fn lead_of(opts: &RenderOpts, indent: usize, w: usize) -> usize {
    // без переноса строк ширина бывает «бесконечной» (usize::MAX / 4) —
    // тогда центрировать не по чему, картинка идёт от края
    let room = if opts.width < usize::MAX / 8 {
        opts.width.saturating_sub(indent)
    } else {
        0
    };
    if room > w {
        indent + (room - w) / 2
    } else {
        indent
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
    let mut cur = Style::default();
    let mut cur_sgr = sgr_open(&cur, opts.profile);
    let mut opened = false;
    for a in atoms {
        if a.br {
            continue; // жёсткий перенос обрабатывается в wrap_runs (split)
        }
        let st = merge_style(base, a.st);
        let sgr = sgr_open(&st, opts.profile);
        if sgr != cur_sgr {
            // открыватель задаёт свои атрибуты и цвета, но не снимает
            // прежние: что останется — снимается только RESET
            if !cur_sgr.is_empty() {
                if carries_over(cur, st, opts.profile) {
                    out.push_str(RESET);
                    opened = false;
                }
            } else {
                opened = false;
            }
            if !sgr.is_empty() {
                out.push_str(&sgr);
                opened = true;
            }
            cur = st;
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
fn wrap_runs(runs: &[Run], width: usize) -> Vec<Vec<Run>> {
    enum Tok {
        /// слово: одна или несколько стилевых частей без пробелов между ними
        Word(Vec<Run>),
        Br,
    }

    /// Дописать в слово накопленную часть прогона `r`; `last` — конец прогона.
    fn piece(word: &mut Vec<Run>, curw: &mut String, r: &Run) {
        if !curw.is_empty() {
            word.push(Run {
                text: std::mem::take(curw),
                st: r.st,
                link: r.link.clone(),
                br: false,
                math: false,
                code: r.code,
            });
        }
    }

    let mut toks: Vec<Tok> = Vec::new();
    let mut word: Vec<Run> = Vec::new();
    let mut curw = String::new();
    for r in runs {
        if r.br {
            piece(&mut word, &mut curw, r);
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
        if r.code {
            // дословная часть слова: пробелы — содержимое кода, слово они
            // не делят и не схлопываются; режется только по клеткам
            curw.push_str(&r.text);
            piece(&mut word, &mut curw, r);
            continue;
        }
        for ch in r.text.chars() {
            if ch == ' ' || ch == '\n' {
                piece(&mut word, &mut curw, r);
                if !word.is_empty() {
                    toks.push(Tok::Word(std::mem::take(&mut word)));
                }
            } else {
                curw.push(ch);
            }
        }
        piece(&mut word, &mut curw, r);
    }
    if !word.is_empty() {
        toks.push(Tok::Word(word));
    }

    // Подсказка адреса уже в прогонах (ставится на закрытии ссылки в
    // build_blocks отдельным прогоном с ведущим пробелом): слово она начинает
    // сама, и если не влезла в остаток строки — переносится на следующую
    // целиком, без ведущего пробела (пробелы между словами токенизатор
    // выбрасывает). Живой гиперссылке (OSC 8) подсказка не добавлялась вовсе.

    /// Дописать группу атомов; не помещающуюся в строку — жёстко по клеткам,
    /// но не внутри графемы: знак после ZWJ продолжает эмодзи-цепочку, и
    /// разрыв перед ним оставлял бы половину глифа в конце строки.
    fn push_atoms(
        cur: &mut Vec<Run>,
        cur_w: &mut usize,
        lines: &mut Vec<Vec<Run>>,
        atoms: Vec<Run>,
        width: usize,
    ) {
        for a in atoms {
            let mut text = String::new();
            // начало текущей экранной единицы (графемы): туда откатывается
            // строка, если единица целиком не влезла
            let mut unit_start = 0usize;
            let mut after_zwj = false;
            for ch in a.text.chars() {
                let cw = char_width(ch);
                // единицу не начинает ни знак после ZWJ, ни нулевой ширины
                // (сам ZWJ, диакритики): они клеятся к предыдущему глифу
                let glue = after_zwj || cw == 0;
                after_zwj = ch == '\u{200D}';
                // перенос — если строка уже не пуста, даже когда это первый знак
                // атома: иначе граница стилей ровно на правом краю давала строку
                // на клетку шире ширины
                if *cur_w + cw > width && (!text.is_empty() || !cur.is_empty()) {
                    if glue && unit_start > 0 {
                        // цепочка не влезла: строка кончается на её начале,
                        // вся единица уходит на следующую строку
                        let unit_tail = text.split_off(unit_start);
                        cur.push(Run {
                            text: std::mem::take(&mut text),
                            ..a.clone()
                        });
                        lines.push(std::mem::take(cur));
                        text = unit_tail;
                        *cur_w = str_width(&text);
                        unit_start = 0;
                    } else {
                        cur.push(Run {
                            text: std::mem::take(&mut text),
                            ..a.clone()
                        });
                        lines.push(std::mem::take(cur));
                        *cur_w = 0;
                    }
                }
                if !glue {
                    unit_start = text.len();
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
                let cw = width_of(&w);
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
                            br: false,
                            math: false,
                            code: false,
                        });
                        cur_w += 1;
                    }
                }
                push_atoms(&mut cur, &mut cur_w, &mut lines, w, width);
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
                mermaid: MermaidMode::Render,
                scripts,
                graphics: Graphics::None,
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
                mermaid: MermaidMode::Render,
                scripts: Scripts::Unicode,
                graphics: Graphics::None,
            },
        )
    }

    /// С цветом диаграмма рисуется точками суб-сетки (Брайль) в цвете линий;
    /// подложки клетки (`48;2;`) нет. Без цвета залитая клетка ничего не
    /// покажет, и схема рисуется линиями
    #[test]
    fn mermaid_pixels_need_colour() {
        let md = "```mermaid\nflowchart TD\n  A[Alpha] --> B[Beta]\n```\n";
        let out = render_osc8(md, Profile::TrueColor, 60);
        assert!(out.contains("\x1b[38;2;"), "нет цвета линий: {out:?}");
        assert!(
            !out.contains("\x1b[48;2;"),
            "подложки быть не должно: {out:?}"
        );
        assert!(
            out.chars().any(|c| ('\u{2800}'..='\u{28ff}').contains(&c)),
            "нет точек Брайля: {out:?}"
        );
        assert!(out.contains("Alpha") && out.contains("Beta"), "{out:?}");
        let plain = render_osc8(md, Profile::Plain, 60);
        assert!(!plain.contains('\x1b'), "{plain:?}");
        assert!(plain.contains("┌───────┐"), "{plain:?}");
    }

    /// живой экран: передача и заполнители с fg = идентификатор
    #[test]
    fn placeholders_carry_the_image_id() {
        let md = "```mermaid\nflowchart TD\n  A --> B\n```\n";
        let opts = RenderOpts {
            profile: Profile::TrueColor,
            width: 60,
            wrap: true,
            osc8: false,
            math: MathMode::Render,
            mermaid: MermaidMode::Render,
            scripts: Scripts::Unicode,
            graphics: Graphics::Placeholders {
                cell: (10, 20),
                bg: (24, 24, 24),
            },
        };
        let out = render(&crate::parse_markdown(md), &opts);
        assert!(
            out.contains("a=T,U=1,C=1,i="),
            "нет передачи: {:?}",
            out.chars().take(200).collect::<String>()
        );
        assert!(out.contains('\u{10EEEE}'), "нет заполнителей");
    }

    /// ни один заполнитель не несёт диакритику негодного номера: kitty не
    /// приклеит её к клетке, и строка поедет
    #[test]
    fn placeholder_bytes_never_carry_unjoinable_numbers() {
        let md = "```mermaid\nflowchart LR\n  A[Широкая подпись] --> B[B]\n```\n";
        let opts = RenderOpts {
            profile: Profile::TrueColor,
            width: 60,
            wrap: true,
            osc8: false,
            math: MathMode::Render,
            mermaid: MermaidMode::Render,
            scripts: Scripts::Unicode,
            graphics: Graphics::Placeholders {
                cell: (9, 18),
                bg: (24, 24, 24),
            },
        };
        let out = render(&crate::parse_markdown(md), &opts);
        assert!(out.contains('\u{10EEEE}'), "нет заполнителей: {out:?}");
        let bad: Vec<char> = UNJOINABLE.iter().map(|&n| diacritic(n)).collect();
        let chars: Vec<char> = out.chars().collect();
        for (i, &c) in chars.iter().enumerate() {
            if c == '\u{10EEEE}' {
                for d in chars[i + 1..].iter().take(2) {
                    assert!(!bad.contains(d), "негодная диакритика {d:?} у заполнителя");
                }
            }
        }
    }

    /// R01: без переноса цитата с чертой не роняет процесс — черта считается
    /// от физической ширины, а не от «бесконечной» width_of
    #[test]
    fn no_wrap_quote_rule_does_not_panic() {
        let opts = RenderOpts {
            profile: Profile::Text,
            width: 28,
            wrap: false,
            osc8: false,
            math: MathMode::Render,
            mermaid: MermaidMode::Render,
            scripts: Scripts::Unicode,
            graphics: Graphics::None,
        };
        let out = render(&crate::parse_markdown("> ---\n"), &opts);
        assert_eq!(out, format!("> {}\n", "─".repeat(26)));
        // вложенная цитата: поле сжимается на каждый префикс
        let out = render(&crate::parse_markdown("> > ---\n"), &opts);
        assert_eq!(out, format!("> > {}\n", "─".repeat(24)));
        // обычный длинный абзац не начинает переноситься
        let out = render(
            &crate::parse_markdown("слово слово слово слово слово\n"),
            &opts,
        );
        assert_eq!(out.lines().count(), 1, "{out:?}");
    }

    /// SGR и OSC 8 снимаются: остаток — видимый текст строки
    fn visible(s: &str) -> String {
        let mut out = String::new();
        let mut chars = s.chars().peekable();
        while let Some(c) = chars.next() {
            if c == '\x1b' {
                match chars.peek() {
                    Some('[') => {
                        for c2 in chars.by_ref() {
                            if c2.is_ascii_alphabetic() {
                                break;
                            }
                        }
                    }
                    Some(']') => {
                        for c2 in chars.by_ref() {
                            if c2 == '\x07' {
                                break;
                            }
                            if c2 == '\x1b' {
                                // ST — «ESC \»: слеш тоже часть закрывателя
                                let _ = chars.next();
                                break;
                            }
                        }
                    }
                    _ => {}
                }
                continue;
            }
            out.push(c);
        }
        out
    }

    /// R02: цветная таблица укладывается в ширину поля — рамка требует
    /// n+1 вертикалей и по пробелу с обеих сторон колонок
    #[test]
    fn colored_table_fits_width() {
        let md = "| a | b |\n|---|---|\n| abcdefghijkl | 123456789012 |\n";
        for profile in [Profile::C16, Profile::C256, Profile::TrueColor] {
            let out = render_md(md, profile, 20);
            for line in out.lines() {
                let v = visible(line);
                assert!(
                    str_width(&v) <= 20,
                    "{profile:?}: {v:?} = {} клеток",
                    str_width(&v)
                );
            }
        }
        // и в пункте списка
        let out = render_md(
            "- | a | b |\n  |---|---|\n  | abcdefghijkl | 123456789012 |\n",
            Profile::C256,
            24,
        );
        for line in out.lines() {
            assert!(str_width(&visible(line)) <= 24, "{line:?}");
        }
    }

    /// R04: подсказка адреса — по всей видимой метке; пустая метка показывает
    /// адрес; живой гиперссылке подсказка не нужна
    #[test]
    fn link_hint_cases() {
        assert_eq!(
            render_md("[текст ](/abc)\n", Profile::Text, 60),
            "текст </abc>\n",
            "метка с хвостовым пробелом не теряет подсказку"
        );
        assert_eq!(
            render_md("[](/abc)\n", Profile::Text, 60),
            "/abc\n",
            "пустая метка — адрес сам текст"
        );
        assert_eq!(
            render_md("[foo bar](bar)\n", Profile::Text, 60),
            "foo bar <bar>\n",
            "адрес сравнивается со всей меткой, а не с последним словом"
        );
        assert_eq!(
            render_md("[foo **bar**](bar)\n", Profile::Text, 60),
            "foo bar <bar>\n",
            "метка со стилями"
        );
        // автоссылка: адрес равен метке — подсказки нет
        assert_eq!(
            render_md("<https://e.com/x>\n", Profile::Text, 60),
            "https://e.com/x\n"
        );
        // с OSC 8 подсказки нет вовсе
        assert_eq!(
            visible(&render_osc8("[текст ](/abc)\n", Profile::TrueColor, 60)),
            "текст\n"
        );
    }

    /// R05: в компактном пункте заголовок и черта не поглощают текст абзаца
    #[test]
    fn compact_item_block_order() {
        assert_eq!(
            render_md("- a\n  ### b\n- c\n", Profile::Text, 60),
            "- a\n  ### b\n- c\n",
            "заголовок после текста пункта, не вместо него"
        );
        let out = render_md("- a\n  ***\n- b\n", Profile::Text, 60);
        let lines: Vec<&str> = out.lines().collect();
        assert_eq!(lines.len(), 3, "{out:?}");
        assert_eq!(lines[0], "- a");
        assert!(lines[1].trim_start().starts_with('─'), "{:?}", lines[1]);
        assert_eq!(lines[2], "- b", "черта после текста пункта");
    }

    /// R06: пустой пункт нумерованного списка не выпадает из нумерации
    #[test]
    fn empty_numbered_item_keeps_number() {
        assert_eq!(
            render_md("1. foo\n2.\n3. bar\n", Profile::Text, 60),
            "1. foo\n2.\n3. bar\n"
        );
        assert_eq!(
            render_md("- a\n-\n- b\n", Profile::Text, 60),
            "- a\n-\n- b\n",
            "и в маркированном"
        );
    }

    /// R07: пробелы инлайн-кода дословны — не схлопываются и не пропадают
    #[test]
    fn code_span_spaces_are_verbatim() {
        assert_eq!(
            render_md("`a  b` и `   `\n", Profile::Text, 60),
            "a  b и    \n",
            "двойной пробел внутри кода и спан из одних пробелов"
        );
        assert_eq!(
            render_md("команда `git commit --amend  ` конец\n", Profile::Text, 60),
            "команда git commit --amend   конец\n",
        );
    }

    /// R08: составной эмодзи (ZWJ-цепочка) не разрывается переносом
    #[test]
    fn zwj_emoji_stays_whole() {
        let out = render_md("1234567👩‍💻X\n", Profile::Text, 9);
        assert_eq!(out, "1234567\n👩‍💻X\n", "{out:?}");
    }

    /// R09: первая строка заполнителей — с тем же отступом, что остальные
    #[test]
    fn placeholder_first_line_is_indented() {
        let md = "- a\n  ```mermaid\n  flowchart TD\n  A-->B\n  ```\n";
        let opts = RenderOpts {
            profile: Profile::TrueColor,
            width: 48,
            wrap: true,
            osc8: false,
            math: MathMode::Render,
            mermaid: MermaidMode::Render,
            scripts: Scripts::Unicode,
            graphics: Graphics::Placeholders {
                cell: (9, 18),
                bg: (24, 24, 24),
            },
        };
        let out = render(&crate::parse_markdown(md), &opts);
        let rows: Vec<usize> = out
            .lines()
            .filter(|l| l.contains('\u{10EEEE}'))
            .map(|l| l.len() - l.trim_start().len())
            .collect();
        assert!(
            rows.len() >= 2,
            "ожидается несколько строк заполнителей: {out:?}"
        );
        assert!(
            rows.iter().all(|&r| r == rows[0]),
            "отступы первой и следующих строк разошлись: {rows:?}"
        );
    }

    /// Контракт рисования по всем профилям: TrueColor и 256 — точки суб-сетки
    /// (Брайль) в цвете; 16, never (Plain) и text — псевдографика; text —
    /// без единого escape-байта. Согласован с README.
    #[test]
    fn mermaid_paint_contract_per_profile() {
        let md = "```mermaid\nflowchart TD\n  A --> B\n```\n";
        let dots = |p| {
            let out = render_md(md, p, 60);
            out.chars().any(|c| ('\u{2800}'..='\u{28ff}').contains(&c))
        };
        let frame = |p| {
            let out = render_md(md, p, 60);
            out.contains('┌') && out.contains('┐')
        };
        assert!(dots(Profile::TrueColor), "TrueColor — Брайль");
        assert!(dots(Profile::C256), "256 — Брайль");
        assert!(frame(Profile::C16), "16 — псевдографика");
        assert!(frame(Profile::Plain), "never — псевдографика");
        let text = render_md(md, Profile::Text, 60);
        assert!(!text.contains('\x1b'), "text — без escape: {text:?}");
        assert!(text.contains('┌'), "text — псевдографика: {text:?}");
    }

    /// Соседние стили не текут один в другой: открыватель задаёт своё, но не
    /// снимает чужое — жирное оставалось на курсиве и на коде следом
    #[test]
    fn adjacent_styles_do_not_leak() {
        let out = render_osc8("x **b**_c_ **d**`e`\n", Profile::TrueColor, 60);
        assert_eq!(
            out,
            "x \x1b[1mb\x1b[0m\x1b[3mc\x1b[0m \x1b[1md\x1b[0m\x1b[38;2;229;192;123me\x1b[0m\n"
        );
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
                    mermaid: MermaidMode::Render,
                    scripts: Scripts::Unicode,
                    graphics: Graphics::None,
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
