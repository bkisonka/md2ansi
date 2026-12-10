//! Микробенчмарк TUI-цикла на большом документе: «нажатие клавиши → кадр».
//!
//! Путь нажатия в --tui: правка буфера → parse_with_mask (2 прохода +
//! маска заборов) → render → HTML-токенизация → блоки → ANSI-строки
//! → нарезка на строки превью. Замеряем каждую ступень на документе ~1 МБ.
//!
//! Запуск: cargo test --release --test bench_big -- --ignored --nocapture
//! (#[ignore], чтобы обычный cargo test не тормозил).

use std::time::Instant;

use md2ansi::ansi::Profile;
use md2ansi::lint::lint;
use md2ansi::render_terminal::{render, RenderOpts};
use md2ansi::MdParser;

/// Смешанный документ ~1 МБ: заголовки, абзацы с инлайн-разметкой,
/// списки, цитаты, таблицы, заборы кода, entity.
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

#[test]
#[ignore]
fn bench_1mb_keystroke_to_frame() {
    let doc = big_doc(1_000_000);
    let mb = doc.len() as f64 / 1e6;
    let parser = MdParser::new();
    let opts = RenderOpts {
        profile: Profile::Plain,
        width: 60,
        wrap: true,
        osc8: false,
    };

    // прогрев (страницы памяти, ветви)
    let _ = parser.parse_with_mask(&doc);

    // 1) parse_with_mask — 2 прохода + маска заборов (то, что делает каждая правка)
    let t = Instant::now();
    let (html, mask) = parser.parse_with_mask(&doc);
    let parse_ms = t.elapsed().as_secs_f64() * 1e3;

    // 2) lint (тоже на каждой правке)
    let t = Instant::now();
    let issues = lint(&doc, &mask, parser.tabs());
    let lint_ms = t.elapsed().as_secs_f64() * 1e3;

    // 3) render: HTML → токенизация → блоки → ANSI на ширину панели (60)
    let t = Instant::now();
    let ansi = render(&html, &opts);
    let render_ms = t.elapsed().as_secs_f64() * 1e3;
    let lines = ansi.lines().count();

    // 4) полный путь «нажатие → кадр»: вставка символа в начало документа
    //    (худший случай: правка сверху, весь документ переразбирается)
    let mut doc2 = doc.clone();
    doc2.insert(0, 'X');
    let t = Instant::now();
    let (html2, _) = parser.parse_with_mask(&doc2);
    let _ = render(&html2, &opts);
    let keystroke_ms = t.elapsed().as_secs_f64() * 1e3;

    println!(
        "документ: {:.2} МБ, {} строк исходника",
        mb,
        doc.lines().count()
    );
    println!(
        "parse_with_mask: {:.1} мс ({:.1} МБ/с)",
        parse_ms,
        mb / (parse_ms / 1e3)
    );
    println!("lint ({} находок): {:.1} мс", issues.len(), lint_ms);
    println!(
        "render → ANSI: {:.1} мс, строк превью: {}",
        render_ms, lines
    );
    println!(
        "итог «нажатие → кадр» (вставка в начало, худший случай): {:.1} мс",
        keystroke_ms
    );
    println!(
        "    из них parse {:.1} мс + render {:.1} мс",
        {
            let t = Instant::now();
            let _ = parser.parse_with_mask(&doc2);
            t.elapsed().as_secs_f64() * 1e3
        },
        {
            let t = Instant::now();
            let _ = render(&html2, &opts);
            t.elapsed().as_secs_f64() * 1e3
        }
    );
    assert!(
        parse_ms < 5000.0,
        "парсинг мегабайта не должен занимать секунды"
    );
}

/// Тот же путь на README-масштабе (~20 КБ) — «обычный» документ.
#[test]
#[ignore]
fn bench_readme_scale() {
    let doc = big_doc(20_000);
    let parser = MdParser::new();
    let _ = parser.parse_with_mask(&doc);
    let t = Instant::now();
    let (html, _) = parser.parse_with_mask(&doc);
    let parse_ms = t.elapsed().as_secs_f64() * 1e3;
    let t = Instant::now();
    let ansi = render(
        &html,
        &RenderOpts {
            profile: Profile::Plain,
            width: 60,
            wrap: true,
            osc8: false,
        },
    );
    let render_ms = t.elapsed().as_secs_f64() * 1e3;
    println!(
        "документ 20 КБ: parse {:.2} мс + render {:.2} мс = {:.2} мс на нажатие, строк: {}",
        parse_ms,
        render_ms,
        parse_ms + render_ms,
        ansi.lines().count()
    );
}
