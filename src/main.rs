//! CLI md2ansi: unix-фильтр Markdown → ANSI.
//!
//! md2ansi [ФАЙЛ…] [--width N] [--no-wrap] [--color РЕЖИМ] [--math РЕЖИМ]
//!         [--mermaid РЕЖИМ] [--ascii-indices] [--osc8] [--mc] [--html] [--lint] [--fix [--write]]
//!         [--tui [ФАЙЛ] [--no-mouse]] [-h|--help]
//!         [-V|--version]
//!
//! Без ФАЙЛОВ (или при «-») читает stdin. Коды выхода: 0 — успех/чисто,
//! 1 — ошибка ввода-вывода/использования, 1 от --lint при error-находках.

use std::io::{IsTerminal, Read, Write};
use std::path::PathBuf;

use md2ansi::ansi::{sgr_open, ColorMode, Profile, Style, RESET};
use md2ansi::lint::{lint, LintIssue};
use md2ansi::math::{MathMode, Scripts};
use md2ansi::mermaid::MermaidMode;
use md2ansi::render_terminal::{image_terminal, Graphics, GraphicsMode, ImageProto};
use md2ansi::render_terminal::{render, RenderOpts};
use md2ansi::width::str_width;
use md2ansi::MdParser;

const VERSION: &str = concat!(
    "md2ansi ",
    env!("CARGO_PKG_VERSION"),
    " — CommonMark 0.31.2 + GFM-таблицы/зачёркивание + формулы (573/573)"
);

const HELP: &str = "\
md2ansi — Markdown → ANSI для терминала (порт парсера md-reader)
Синтаксис: CommonMark + GFM-таблицы и зачёркивание; формулы $…$ и $$…$$
и запись LaTeX \\(...\\) и \\[...\\] распознаются и рисуются знаками Unicode:
дробь с чертой, степени и индексы. --math source — исходник LaTeX как есть.
Блок-схемы mermaid в заборах ```mermaid рисуются знаками псевдографики;
--mermaid source — исходник как есть.
--ascii-indices — степени и индексы всегда как x^2 и y_1 (для шрифтов
без знаков ⁴ и ᵢ).

ИСПОЛЬЗОВАНИЕ:
    md2ansi [ФАЙЛ…] [ФЛАГИ]        без файлов или с «-» — читает stdin

ФЛАГИ:
    --width N        ширина терминала (по умолчанию $COLUMNS или 80)
    --no-wrap        не переносить строки (жёсткие <br> работают)
    --color РЕЖИМ    auto | always | never | text | truecolor | 256 | 16
                     (text — без escape-последовательностей вообще)
    --math РЕЖИМ     render | source — формулы нарисованными (по умолчанию:
                     дробь с чертой, степени и индексы знаками Unicode) или
                     исходником LaTeX как есть
    --mermaid РЕЖИМ   render | source — блок-схемы в заборах ```mermaid
    --graphics РЕЖИМ  auto | image | none — диаграммы картинкой, где терминал
                     умеет протокол картинок (kitty, iTerm2, …)
                     нарисованными (по умолчанию) или исходником как есть
    --ascii-indices  степени и индексы всегда записью x^2 и y_1 — для
                     шрифтов, где знаков ⁴ и ᵢ нет (иначе они выходят
                     знаками Unicode, где те есть: x², y₁)
    --osc8           гиперссылки OSC 8 (иначе адрес — подсказкой)
    --mc             вывод для встроенного просмотрщика mc: как --color=text,
                     ширина — не больше терминала. Распознаётся и без флага:
                     без --color и с --color=always; явная палитра
                     (truecolor/256/16) сильнее
    --html           выдать HTML парсера вместо ANSI (отладка)
    --lint           отчёт о проблемах разметки; exit 1 при ошибках
    --fix            исправленная разметка вместо ANSI (stdout)
    --write          с --fix: записать исправления в файлы (не для stdin)
    --tui [ФАЙЛ]     редактор с живым превью: слева текст, справа рендер;
                     строки длиннее панели переносятся по её ширине;
                     без ФАЙЛа — пустой буфер (Ctrl+O — выбрать файл,
                     Ctrl+S спросит имя при первом сохранении). --math,
                     --mermaid и --ascii-indices действуют и на превью
    --no-mouse       с --tui: не захватывать мышь — клик и колесо не работают,
                     выделение текста перетаскиванием остаётся за терминалом
    -h, --help       эта справка
    -V, --version    версия

ОКРУЖЕНИЕ:
    NO_COLOR, CLICOLOR_FORCE, COLORTERM, TERM, COLUMNS — стандартные;
    MC_EXT_FILENAME — задаёт mc командам %view (по нему md2ansi узнаёт
    встроенный просмотрщик)

ПРИМЕРЫ:
    md2ansi README.md | less -R
    md2ansi --lint doc.md
    git diff | md2ansi

Интеграция с mc (~/.config/mc/mc.ext.ini или ~/.local/share/mc/mc.ext.ini).
Встроенный просмотрщик mc не разбирает ANSI: escape-последовательности он
показывает как текст. md2ansi распознаёт его по окружению и выдаёт чистый
текст. Путь к бинарнику — полный:
    [md]
    Regex=\\\\.md$
    View=%view{ascii} /полный/путь/md2ansi %f
    Edit=/полный/путь/md2ansi --tui %f

Edit= — правка по F4 редактором md2ansi: строки переносятся по ширине
панели, справа живое превью; Ctrl+Q возвращает в mc.
";

/// какой протокол передавать: у kitty — graphics protocol, у iTerm2 — свой
fn image_proto() -> ImageProto {
    match std::env::var("TERM_PROGRAM") {
        Ok(v) if v == "iTerm.app" => ImageProto::Osc1337,
        _ => ImageProto::EscG,
    }
}

/// Graphics для RenderOpts: только в живой терминал и с известным размером
/// клетки — без него картинку точно не выровнять. Вызывается ПОСЛЕ выбора
/// профиля: text и исходник диаграмм не должны и опроса терминала
fn graphics(mode: Option<&GraphicsMode>) -> Graphics {
    let on = match mode.copied().unwrap_or(GraphicsMode::Auto) {
        GraphicsMode::None => false,
        GraphicsMode::Image => true,
        GraphicsMode::Auto => image_terminal(),
    };
    if !on || !std::io::stdout().is_terminal() {
        return Graphics::None;
    }
    match md2ansi::tty::probe_cell_pixels() {
        Some((w, h)) => Graphics::Image {
            cell: (w, h),
            proto: image_proto(),
        },
        None => Graphics::None,
    }
}

struct Args {
    files: Vec<String>,
    width: Option<usize>,
    no_wrap: bool,
    color: Option<ColorMode>,
    math: Option<MathMode>,
    mermaid: Option<MermaidMode>,
    graphics: Option<GraphicsMode>,
    ascii_indices: bool,
    osc8: bool,
    mc: bool,
    html: bool,
    lint: bool,
    fix: bool,
    write: bool,
    tui: bool,
    no_mouse: bool,
}

fn parse_args(args: &[String]) -> Result<Args, String> {
    let mut out = Args {
        files: Vec::new(),
        width: None,
        no_wrap: false,
        color: None,
        math: None,
        mermaid: None,
        graphics: None,
        ascii_indices: false,
        osc8: false,
        mc: false,
        html: false,
        lint: false,
        fix: false,
        write: false,
        tui: false,
        no_mouse: false,
    };
    // разворачиваем форму «--флаг=значение» в два элемента
    let mut flat: Vec<String> = Vec::new();
    for a in args {
        if let Some(eq) = a.find('=') {
            let name = &a[..eq];
            if matches!(
                name,
                "--color" | "--width" | "--math" | "--mermaid" | "--graphics"
            ) {
                flat.push(name.to_string());
                flat.push(a[eq + 1..].to_string());
                continue;
            }
        }
        flat.push(a.clone());
    }
    let args = &flat;

    let mut i = 0;
    while i < args.len() {
        let a = args[i].as_str();
        match a {
            "-h" | "--help" => {
                print!("{HELP}");
                std::process::exit(0);
            }
            "-V" | "--version" => {
                println!("{VERSION}");
                std::process::exit(0);
            }
            "--width" => {
                i += 1;
                let v = args.get(i).ok_or("--width требует число")?;
                out.width = Some(
                    v.parse()
                        .map_err(|_| format!("--width: плохое число «{v}»"))?,
                );
            }
            "--no-wrap" => out.no_wrap = true,
            "--color" => {
                i += 1;
                let v = args.get(i).ok_or("--color требует режим")?;
                out.color = Some(
                    ColorMode::parse(v)
                        .ok_or_else(|| format!("--color: неизвестный режим «{v}»"))?,
                );
            }
            "--math" => {
                i += 1;
                let v = args.get(i).ok_or("--math требует режим")?;
                out.math = Some(
                    MathMode::parse(v).ok_or_else(|| format!("--math: неизвестный режим «{v}»"))?,
                );
            }
            "--mermaid" => {
                i += 1;
                let v = args.get(i).ok_or("--mermaid требует режим")?;
                out.mermaid = Some(
                    MermaidMode::parse(v)
                        .ok_or_else(|| format!("--mermaid: неизвестный режим «{v}»"))?,
                );
            }
            "--graphics" => {
                i += 1;
                let v = args.get(i).ok_or("--graphics требует режим")?;
                out.graphics = Some(
                    GraphicsMode::parse(v)
                        .ok_or_else(|| format!("--graphics: неизвестный режим «{v}»"))?,
                );
            }
            "--ascii-indices" => out.ascii_indices = true,
            "--osc8" => out.osc8 = true,
            "--mc" => out.mc = true,
            "--html" => out.html = true,
            "--lint" => out.lint = true,
            "--fix" => out.fix = true,
            "--write" => out.write = true,
            "--tui" => out.tui = true,
            "--no-mouse" => out.no_mouse = true,
            "-" => out.files.push("-".to_string()),
            // любой другой дефис — флаг: файл с таким именем задаётся как ./…
            _ if a.starts_with('-') => {
                return Err(format!("неизвестный флаг «{a}» (см. --help; файл — ./{a})"))
            }
            _ => out.files.push(a.to_string()),
        }
        i += 1;
    }
    Ok(out)
}

fn read_source(name: &str) -> Result<String, String> {
    if name == "-" {
        let mut buf = Vec::new();
        std::io::stdin()
            .read_to_end(&mut buf)
            .map_err(|e| format!("stdin: {e}"))?;
        // вход — валидный UTF-8Markdown; иное — честная ошибка
        String::from_utf8(buf).map_err(|_| "stdin: не UTF-8".to_string())
    } else {
        std::fs::read_to_string(name).map_err(|e| format!("{name}: {e}"))
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let parsed = match parse_args(&args) {
        Ok(a) => a,
        Err(e) => {
            eprintln!("md2ansi: {e}");
            std::process::exit(1);
        }
    };
    if parsed.write && !parsed.fix {
        eprintln!("md2ansi: --write имеет смысл только вместе с --fix");
        std::process::exit(1);
    }
    if parsed.no_mouse && !parsed.tui {
        eprintln!("md2ansi: --no-mouse имеет смысл только вместе с --tui");
        std::process::exit(1);
    }
    if parsed.tui && (parsed.fix || parsed.write || parsed.lint || parsed.html) {
        eprintln!("md2ansi: --tui несовместим с --fix/--write/--lint/--html");
        std::process::exit(1);
    }
    if parsed.fix && (parsed.lint || parsed.html) {
        eprintln!("md2ansi: --fix несовместим с --lint/--html");
        std::process::exit(1);
    }
    if parsed.mc && parsed.color.is_some_and(forced_palette) {
        eprintln!(
            "md2ansi: --mc несовместим с --color=truecolor/256/16 — \
             просмотрщик mc показывает escape-последовательности как текст"
        );
        std::process::exit(1);
    }
    let code = run(&parsed);
    std::process::exit(code);
}

fn scripts(args: &Args) -> Scripts {
    if args.ascii_indices {
        Scripts::Ascii
    } else {
        Scripts::Unicode
    }
}

/// Палитра, заданная явно: не пересчитывается авто-определением.
fn forced_palette(mode: ColorMode) -> bool {
    matches!(
        mode,
        ColorMode::TrueColor | ColorMode::C256 | ColorMode::C16
    )
}

/// Команда запущена из mc.ext как `%view{…}`: mc задаёт MC_EXT_FILENAME, а все
/// потоки команды — трубы (у команд Open= stdin остаётся терминалом).
fn in_mc_viewer() -> bool {
    std::env::var_os("MC_EXT_FILENAME").is_some()
        && !std::io::stdout().is_terminal()
        && !std::io::stdin().is_terminal()
}

fn run(args: &Args) -> i32 {
    if args.tui {
        let path = args.files.iter().find(|f| f != &"-").map(PathBuf::from);
        let (math, scripts) = (args.math.unwrap_or(MathMode::Render), scripts(args));
        let mouse = !args.no_mouse;
        let mermaid = args.mermaid.unwrap_or(MermaidMode::Render);
        // явный --graphics=none доходит до TUI: никакой передачи картинок
        // и никаких запросов метрики, мышь работает как раньше
        let gmode = args.graphics.unwrap_or(GraphicsMode::Auto);
        return match md2ansi::tui::run(&path, math, mermaid, scripts, mouse, gmode) {
            Ok(()) => 0,
            Err(e) => {
                eprintln!("md2ansi: {e}");
                1
            }
        };
    }
    let names: Vec<String> = if args.files.is_empty() {
        vec!["-".to_string()]
    } else {
        args.files.clone()
    };
    let mut sources = Vec::new();
    for name in &names {
        match read_source(name) {
            Ok(s) => sources.push((name.as_str(), s)),
            Err(e) => {
                eprintln!("md2ansi: {e}");
                return 1;
            }
        }
    }

    let parser = MdParser::new();

    if args.html {
        // отладочный режим: чистый HTML парсера
        let mut out = String::new();
        for (i, (_, src)) in sources.iter().enumerate() {
            if sources.len() > 1 {
                out.push_str(&format!("<!-- {} -->\n", names[i]));
            }
            out.push_str(&parser.parse(src));
        }
        if let Err(code) = write_or_report(out.as_bytes()) {
            return code;
        }
        return 0;
    }

    if args.lint {
        let mut had_error = false;
        let mut buf = String::new();
        for (name, src) in &sources {
            let (_, mask) = parser.parse_with_mask(src);
            let issues = lint(src, &mask);
            if sources.len() > 1 && !issues.is_empty() {
                buf.push_str(&format!("{name}:\n"));
            }
            for it in &issues {
                buf.push_str(&format_issue(it));
                if !it.warn {
                    had_error = true;
                }
            }
        }
        if let Err(code) = write_or_report(buf.as_bytes()) {
            return code;
        }
        return if had_error { 1 } else { 0 };
    }

    if args.fix {
        let mut buf = String::new();
        for (name, src) in &sources {
            // какие строки — дословные (блоки формул), знает только парсер
            let (_, mask) = parser.parse_with_mask(src);
            let fixed = md2ansi::lint::fix(src, &mask);
            if args.write {
                if *name == "-" {
                    eprintln!("md2ansi: --write нельзя применить к stdin (вывод в stdout)");
                    return 1;
                }
                if let Err(e) = std::fs::write(name, &fixed) {
                    eprintln!("md2ansi: {name}: {e}");
                    return 1;
                }
                // молчаливая перезапись файла — плохой сюрприз: говорим, что
                // именно записали (и молчим, если править было нечего)
                if fixed != *src {
                    eprintln!("md2ansi: {name}: правки записаны");
                }
            } else {
                buf.push_str(&fixed);
            }
        }
        if !args.write {
            if let Err(code) = write_or_report(buf.as_bytes()) {
                return code;
            }
        }
        return 0;
    }

    // ширина: --width > COLUMNS > 80
    let mut width = args.width.unwrap_or_else(|| {
        std::env::var("COLUMNS")
            .ok()
            .and_then(|c| c.parse().ok())
            .filter(|&w| w >= 16)
            .unwrap_or(80)
    });
    // Встроенный просмотрщик mc не разбирает ANSI: escape-последовательности
    // он показывает как текст. Поэтому для него — чистый текст (--mc или
    // авто-распознавание; явно заданная палитра сильнее авто-распознавания).
    let mc = args.mc || (args.color.map(forced_palette) != Some(true) && in_mc_viewer());
    let profile = if mc {
        Profile::Text
    } else {
        args.color
            .unwrap_or(ColorMode::Auto)
            .detect(std::io::stdout().is_terminal())
    };
    if mc {
        // просмотрщик занимает терминал целиком: более широкие строки
        // он переносил бы сам, ломая раскладку. mc ширину не передаёт —
        // берём у настоящего терминала
        if let Some(cols) = md2ansi::tty::terminal_cols() {
            width = width.min(cols);
        }
    }
    // OSC 8: --osc8 перекрывает; иначе — tty + известный терминал
    let osc8 = args.osc8
        || (std::io::stdout().is_terminal()
            && md2ansi::ansi::osc8_supported(&|k| std::env::var(k).ok()));
    let mermaid = args.mermaid.unwrap_or(MermaidMode::Render);
    // графика выбирается ПОСЛЕ эффективного профиля: text и исходник
    // диаграмм не отправляют в терминал ни запросов, ни картинок — даже
    // интерактивному (раньше 11 ESC-байтов уходили до выбора режима)
    let graphics = if profile == Profile::Text || mermaid == MermaidMode::Source {
        Graphics::None
    } else {
        graphics(args.graphics.as_ref())
    };
    let opts = RenderOpts {
        profile,
        width,
        wrap: !args.no_wrap,
        osc8,
        math: args.math.unwrap_or(MathMode::Render),
        mermaid,
        scripts: scripts(args),
        graphics,
    };

    let mut out = String::new();
    for (i, (_, src)) in sources.iter().enumerate() {
        if sources.len() > 1 {
            out.push_str(&file_header(&names[i], profile, width));
        }
        out.push_str(&render(&parser.parse(src), &opts));
    }
    match write_or_report(out.as_bytes()) {
        Ok(()) => 0,
        Err(code) => code,
    }
}

/// Записать результат и доложить об ошибке записи: раньше `let _ =` делал
/// «успех» при закрытом stdout (файл только на чтение, полный диск).
/// Оборванная труба (`md2ansi big.md | head`) — нормальный конец фильтра:
/// тихий ноль, без сообщения об ошибке. Проверка через `Stdout` не видит
/// беду: Rust std подменяет EBADF фиктивным успехом записи, поэтому на
/// Unix пишем в сырой дескриптор 1, где ошибка честная
fn write_or_report(bytes: &[u8]) -> Result<(), i32> {
    #[cfg(unix)]
    let write = {
        use std::os::unix::io::FromRawFd;
        // SAFETY: дескриптор 1 существует весь срок процесса; File не наш,
        // поэтому не закрываем его (forget)
        // File::from_raw_fd не выделяет буфер: каждый write_all идёт в fd сам
        let mut out = unsafe { std::fs::File::from_raw_fd(1) };
        let r = out.write_all(bytes).and_then(|_| out.flush());
        std::mem::forget(out);
        r
    };
    #[cfg(not(unix))]
    let write = {
        let mut stdout = std::io::stdout();
        stdout.write_all(bytes).and_then(|_| stdout.flush())
    };
    match write {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::BrokenPipe => Ok(()),
        Err(e) => {
            eprintln!("md2ansi: вывод: {e}");
            Err(1)
        }
    }
}

/// Заголовок файла при нескольких входах: «─── имя ───» во всю ширину.
fn file_header(name: &str, profile: Profile, width: usize) -> String {
    let label = format!("─── {name} ");
    let dash = "─".repeat(width.saturating_sub(str_width(&label)).max(1));
    if profile.is_plain() {
        format!("{label}{dash}\n")
    } else {
        format!(
            "{}{label}{dash}{}\n",
            sgr_open(&Style::default().with_dim(), profile),
            RESET
        )
    }
}

fn format_issue(it: &LintIssue) -> String {
    let kind = if it.warn { "warn" } else { "error" };
    format!("строка {}: [{kind}] {}\n", it.line, it.msg)
}
