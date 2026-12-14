//! Микробенчмарк TUI-цикла на большом документе: «нажатие клавиши → кадр».
//!
//! Путь тот же, что в tui::refresh_preview после каждой правки: текст
//! буфера (Editor::text) → parse_with_mask (2 прохода + маска заборов)
//! → lint → render (HTML → токенизация → блоки → ANSI) → нарезка на строки
//! превью. Профиль — 256 цветов, как в обычном цветном терминале: SGR и
//! подсветка кода стоят дороже, чем Plain (он тоже печатается для сравнения).
//!
//! Запуск: cargo test --release --test bench_big -- --ignored --nocapture
//! (#[ignore], чтобы обычный cargo test не тормозил).
//!
//! Бюджет на 1 МБ: parse ≤ 50 мс, нажатие → кадр ≤ 150 мс.

use std::hint::black_box;
use std::time::Instant;

use md2ansi::ansi::Profile;
use md2ansi::editor::Editor;
use md2ansi::lint::lint;
use md2ansi::math::{MathMode, Scripts};
use md2ansi::mermaid::MermaidMode;
use md2ansi::render_terminal::{render, Graphics, RenderOpts};
use md2ansi::MdParser;

/// ширина панели превью, как в --tui на терминале 120 колонок
const PREVIEW_WIDTH: usize = 60;
/// число повторов полной правки: берём медиану
const RUNS: usize = 7;

const PARSE_BUDGET_MS: f64 = 50.0;
const FRAME_BUDGET_MS: f64 = 150.0;

fn ms(d: std::time::Duration) -> f64 {
    d.as_secs_f64() * 1e3
}

fn opts(profile: Profile) -> RenderOpts {
    RenderOpts {
        graphics: Graphics::None,
        profile,
        width: PREVIEW_WIDTH,
        wrap: true,
        osc8: false,
        math: MathMode::Render,
        mermaid: MermaidMode::Render,
        scripts: Scripts::Unicode,
    }
}

/// Смешанный документ: заголовки, абзацы с инлайн-разметкой, списки,
/// цитаты, таблицы, заборы кода, entity.
fn big_doc(target: usize) -> String {
    let mut out = String::with_capacity(target + 4096);
    let mut i = 0usize;
    while out.len() < target {
        i += 1;
        out.push_str(&format!("## Раздел {i}\n\n"));
        out.push_str(&format!(
            "Абзац {i} с **жирным**, *курсивом*, `кодом`, \
             [ссылкой](https://example.com/{i}) и entity &copy; &mdash; \
             немного текста для объёма, чтобы абзац не был коротким.\n\n"
        ));
        out.push_str(&format!(
            "- пункт {i}.1\n- пункт {i}.2\n  - вложенный {i}\n\n"
        ));
        out.push_str("> Цитата раздела\n> в две строки\n\n");
        out.push_str(&format!(
            "| Колонка A {i} | B | C |\n|---|:--:|--:|\n| a | 1 | x |\n| b | 2 | y |\n\n"
        ));
        if i % 3 == 0 {
            out.push_str(
                "```rust\nfn section(n: usize) -> bool {\n    n % 2 == 0 // чёт\n}\n```\n\n",
            );
        }
        if i % 5 == 0 {
            out.push_str("1. раз\n2. два\n3. три\n\n");
        }
    }
    out
}

/// Редактор с документом и курсором в начале: вставка сверху — худший
/// случай, документ переразбирается целиком.
fn editor_with(doc: &str) -> Editor {
    Editor::new(doc)
}

/// Документ, забитый формулами: инлайн в каждом абзаце (в том числе цены —
/// не формулы), блоки `$$` обеих форм, забор ```math, цитата и пункт списка
/// с формулами; абзац из одних непарных `$` — плотный поиск закрывающего.
/// То же в записи LaTeX: `\(...\)`, блок `\[`, ложная ссылка `\[x\](y)` —
/// текст, абзац из непарных `\(`. Пара `$$` на двух строках — в абзаце и
/// ленивой строкой пункта: на каждую одинокую `$$` блочный разбор спрашивает
/// инлайн-сканер, закрывает ли она открытую пару.
fn math_doc(target: usize) -> String {
    let mut out = String::with_capacity(target + 4096);
    let mut i = 0usize;
    while out.len() < target {
        i += 1;
        out.push_str(&format!("## Раздел {i}\n\n"));
        out.push_str(&format!(
            "Параграф {i} с формулой $ax^2 + bx + c = 0$ в тексте, ещё \
             $\\frac{{a}}{{b}} + \\sqrt{{c_{i}}}$ и ценой $100 и $200 — \
             не формула. Немного текста для объёма, чтобы абзац был длиннее \
             ширины превью и переносился по формулам.\n\n"
        ));
        out.push_str("$$\n\\frac{-b \\pm \\sqrt{b^2 - 4ac}}{2a}\n$$\n\n");
        out.push_str(&format!("$$E_{{{i}}} = mc^2$$\n\n"));
        out.push_str("> $$\\sum_{k=1}^{n} k = \\frac{n(n+1)}{2}$$\n\n");
        out.push_str("- пункт с $x_i + y_i$ и $2 + 2 = 4$\n- пункт\n  $$\n  a = b\n  $$\n\n");
        out.push_str(&format!("$$x_{{{i}}} = 1\n$$\n\n"));
        out.push_str(&format!("- текст с парой $$y_{{{i}}}\n$$\n\n"));
        if i % 3 == 0 {
            out.push_str("```math\nx' = f(x) + 42\n```\n\n");
        }
        out.push_str(&format!("{}\n\n", "$a ".repeat(20)));
        out.push_str(
            "Запись LaTeX: \\(x_i^2 + y_j\\) в тексте, блок \\[a + b\\] в абзаце и \
             ложная ссылка \\[x\\](y) — текст, не формула.\n\n",
        );
        out.push_str("\\[\n\\frac{a + b}{c}\n\\]\n\n");
        out.push_str(&format!("{}\n\n", "\\(a ".repeat(20)));
    }
    out
}

/// Документ, забитый диаграммами mermaid: на каждые полкилобайта — две
/// блок-схемы (развилка с циклом и подписями, ромб), попадаются не
/// разобравшиеся и другого типа — они выходят исходником, но тоже
/// разбираются заново на каждой правке.
fn mermaid_doc(target: usize) -> String {
    let mut out = String::with_capacity(target + 4096);
    let mut i = 0usize;
    while out.len() < target {
        i += 1;
        out.push_str("Абзац с **жирным** и `кодом` до диаграммы.\n\n");
        out.push_str(concat!(
            "```mermaid\n",
            "flowchart TD\n",
            "    S([Start]) --> C{OK?}\n",
            "    C -->|yes| P[Process]\n",
            "    C -->|no| E([Error])\n",
            "    P --> D[(Store)]\n",
            "    E -.-> S\n",
            "```\n\n",
        ));
        out.push_str(concat!(
            "```mermaid\n",
            "graph LR\n",
            "  A --> B --> C\n",
            "  A --> C\n",
            "  B --> D\n",
            "  C --> D\n",
            "```\n\n",
        ));
        if i % 4 == 0 {
            out.push_str("```mermaid\nflowchart TD\n  A[Start\n```\n\n");
        }
        if i % 7 == 0 {
            out.push_str("```mermaid\nsequenceDiagram\n  A->>B: hi\n```\n\n");
        }
        out.push_str(&format!("Абзац {i} после диаграммы.\n\n"));
    }
    out
}

/// Полный путь одной правки — как в event_loop после клавиши.
fn frame_after_keypress(editor: &mut Editor, parser: &MdParser, profile: Profile) -> f64 {
    editor.insert_char('X');
    let t = Instant::now();
    let text = editor.text();
    let (html, mask) = parser.parse_with_mask(&text);
    let issues = lint(&text, &mask).len();
    let ansi = render(&html, &opts(profile));
    let preview: Vec<String> = ansi.lines().map(str::to_string).collect();
    black_box((preview, issues, ansi));
    ms(t.elapsed())
}

fn median(v: &mut [f64]) -> f64 {
    v.sort_by(|a, b| a.partial_cmp(b).unwrap());
    v[v.len() / 2]
}

/// Время ступеней одного прохода (мс) и то, что они производят.
struct Stages {
    text_ms: f64,
    parse_ms: f64,
    lint_ms: f64,
    render_ms: f64,
    split_ms: f64,
    issues: usize,
    lines: usize,
}

impl Stages {
    /// Медиана по каждой ступени; находки и строки детерминированы — из
    /// последнего прогона.
    fn median(v: &[Stages]) -> Stages {
        fn med(mut xs: Vec<f64>) -> f64 {
            xs.sort_by(|a, b| a.partial_cmp(b).unwrap());
            xs[xs.len() / 2]
        }
        let field = |f: fn(&Stages) -> f64| med(v.iter().map(f).collect());
        let last = v.last().expect("RUNS ≥ 1");
        Stages {
            text_ms: field(|s| s.text_ms),
            parse_ms: field(|s| s.parse_ms),
            lint_ms: field(|s| s.lint_ms),
            render_ms: field(|s| s.render_ms),
            split_ms: field(|s| s.split_ms),
            issues: last.issues,
            lines: last.lines,
        }
    }
}

/// Разбивка пути по ступеням (для печати).
fn breakdown(editor: &Editor, parser: &MdParser, profile: Profile) -> Stages {
    let t = Instant::now();
    let text = editor.text();
    let text_ms = ms(t.elapsed());
    let t = Instant::now();
    let (html, mask) = parser.parse_with_mask(&text);
    let parse_ms = ms(t.elapsed());
    let t = Instant::now();
    let issues = lint(&text, &mask).len();
    let lint_ms = ms(t.elapsed());
    let t = Instant::now();
    let ansi = render(&html, &opts(profile));
    let render_ms = ms(t.elapsed());
    let t = Instant::now();
    let preview: Vec<String> = ansi.lines().map(str::to_string).collect();
    Stages {
        text_ms,
        parse_ms,
        lint_ms,
        render_ms,
        split_ms: ms(t.elapsed()),
        issues,
        lines: preview.len(),
    }
}

/// Серия правок: медиана «нажатие → кадр» и медианы ступеней по RUNS
/// повторам. Одна выборка ступеней ловит разогрев машины: в прогоне сразу
/// после LTO-сборки parse показал 62 мс — при 36–45 мс на остальных.
fn measure(doc: &str, parser: &MdParser, profile: Profile) -> (f64, Stages) {
    let mut frames = Vec::with_capacity(RUNS);
    let mut stages = Vec::with_capacity(RUNS);
    for _ in 0..RUNS {
        frames.push(frame_after_keypress(&mut editor_with(doc), parser, profile));
        stages.push(breakdown(&editor_with(doc), parser, profile));
    }
    (median(&mut frames), Stages::median(&stages))
}

#[test]
#[ignore]
fn bench_1mb_keystroke_to_frame() {
    let doc = big_doc(1_000_000);
    let mb = doc.len() as f64 / 1e6;
    let parser = MdParser::new();
    // прогрев (страницы памяти, ветви)
    let _ = parser.parse_with_mask(&doc);

    println!(
        "документ: {:.2} МБ, {} строк исходника, превью на {} колонок",
        mb,
        doc.lines().count(),
        PREVIEW_WIDTH
    );
    let mut parse_ms = 0.0;
    for profile in [Profile::Plain, Profile::C256] {
        let (frame, s) = measure(&doc, &parser, profile);
        if profile == Profile::C256 {
            parse_ms = s.parse_ms;
        }
        println!(
            "{:?}: нажатие → кадр (медиана из {}, вставка в начало): {:.1} мс",
            profile, RUNS, frame
        );
        println!(
            "    из них: буфер → текст {:.1} мс, parse {:.1} мс, lint {:.1} мс ({} находок), \
             render {:.1} мс, нарезка строк {:.1} мс ({} строк)",
            s.text_ms, s.parse_ms, s.lint_ms, s.issues, s.render_ms, s.split_ms, s.lines
        );
        assert!(
            frame <= FRAME_BUDGET_MS,
            "{:?}: нажатие → кадр {:.1} мс — бюджет {} мс; сначала профиль, потом оптимизация",
            profile,
            frame,
            FRAME_BUDGET_MS
        );
    }
    assert!(
        parse_ms <= PARSE_BUDGET_MS,
        "parse {:.1} мс — бюджет {} мс",
        parse_ms,
        PARSE_BUDGET_MS
    );
}

/// Тот же путь на 1 МБ, забитом формулами: бюджет прежний.
#[test]
#[ignore]
fn bench_math_heavy_1mb() {
    let doc = math_doc(1_000_000);
    let parser = MdParser::new();
    // прогрев (страницы памяти, ветви)
    let _ = parser.parse_with_mask(&doc);
    println!(
        "документ с формулами: {:.2} МБ, {} строк исходника, превью на {} колонок",
        doc.len() as f64 / 1e6,
        doc.lines().count(),
        PREVIEW_WIDTH
    );
    let mut parse_ms = 0.0;
    for profile in [Profile::Plain, Profile::C256] {
        let (frame, s) = measure(&doc, &parser, profile);
        if profile == Profile::C256 {
            parse_ms = s.parse_ms;
        }
        println!(
            "{:?}: нажатие → кадр (медиана из {}, вставка в начало): {:.1} мс",
            profile, RUNS, frame
        );
        println!(
            "    из них: буфер → текст {:.1} мс, parse {:.1} мс, lint {:.1} мс ({} находок), \
             render {:.1} мс, нарезка строк {:.1} мс ({} строк)",
            s.text_ms, s.parse_ms, s.lint_ms, s.issues, s.render_ms, s.split_ms, s.lines
        );
        assert!(
            frame <= FRAME_BUDGET_MS,
            "{:?}: нажатие → кадр {:.1} мс — бюджет {} мс; сначала профиль, потом оптимизация",
            profile,
            frame,
            FRAME_BUDGET_MS
        );
    }
    assert!(
        parse_ms <= PARSE_BUDGET_MS,
        "parse {:.1} мс — бюджет {} мс",
        parse_ms,
        PARSE_BUDGET_MS
    );
}

/// Тот же путь на 1 МБ, забитом диаграммами: бюджет прежний.
#[test]
#[ignore]
fn bench_mermaid_heavy_1mb() {
    let doc = mermaid_doc(1_000_000);
    let parser = MdParser::new();
    // прогрев (страницы памяти, ветви)
    let _ = parser.parse_with_mask(&doc);
    println!(
        "документ с диаграммами: {:.2} МБ, {} строк исходника, {} заборов mermaid",
        doc.len() as f64 / 1e6,
        doc.lines().count(),
        doc.matches("```mermaid").count(),
    );
    let mut parse_ms = 0.0;
    for profile in [Profile::Plain, Profile::C256] {
        let (frame, s) = measure(&doc, &parser, profile);
        if profile == Profile::C256 {
            parse_ms = s.parse_ms;
        }
        println!(
            "{:?}: нажатие → кадр (медиана из {}, вставка в начало): {:.1} мс",
            profile, RUNS, frame
        );
        println!(
            "    из них: буфер → текст {:.1} мс, parse {:.1} мс, lint {:.1} мс ({} находок), \
             render {:.1} мс, нарезка строк {:.1} мс ({} строк)",
            s.text_ms, s.parse_ms, s.lint_ms, s.issues, s.render_ms, s.split_ms, s.lines
        );
        assert!(
            frame <= FRAME_BUDGET_MS,
            "{:?}: нажатие → кадр {:.1} мс — бюджет {} мс; сначала профиль, потом оптимизация",
            profile,
            frame,
            FRAME_BUDGET_MS
        );
    }
    assert!(
        parse_ms <= PARSE_BUDGET_MS,
        "parse {:.1} мс — бюджет {} мс",
        parse_ms,
        PARSE_BUDGET_MS
    );
}

/// Тот же путь на README-масштабе (~20 КБ) — «обычный» документ.
#[test]
#[ignore]
fn bench_readme_scale() {
    let doc = big_doc(20_000);
    let parser = MdParser::new();
    let _ = parser.parse_with_mask(&doc);
    for profile in [Profile::Plain, Profile::C256] {
        let (frame, s) = measure(&doc, &parser, profile);
        println!(
            "документ 20 КБ, {:?}: parse {:.2} + lint {:.2} + render {:.2} + нарезка {:.2} мс; \
             нажатие → кадр (медиана из {}): {:.2} мс",
            profile, s.parse_ms, s.lint_ms, s.render_ms, s.split_ms, RUNS, frame
        );
    }
}
