//! Снапшот-тесты ANSI-рендера: фикстуры × пять профилей цвета.
//! Золотые файлы перегенерируются scripts/make-snapshots.sh после
//! осознанного изменения стилей (палитра — константы в src/ansi.rs).

use md2ansi::ansi::{ColorMode, Profile};
use md2ansi::math::{MathMode, Scripts};
use md2ansi::mermaid::MermaidMode;
use support::json::parse_examples;

mod support;
use md2ansi::render_terminal::{render, Graphics, RenderOpts};

fn opts_for(profile: Profile) -> RenderOpts {
    RenderOpts {
        graphics: Graphics::None,
        profile,
        width: 60,
        wrap: true,
        osc8: false,
        math: MathMode::Render,
        mermaid: MermaidMode::Render,
        scripts: Scripts::Unicode,
    }
}

fn profiles() -> [(&'static str, Profile); 5] {
    [
        ("text", Profile::Text),
        ("plain", Profile::Plain),
        ("c16", Profile::C16),
        ("c256", Profile::C256),
        ("truecolor", Profile::TrueColor),
    ]
}

/// Фикстуры: demo и edge — общая разметка, math — формулы (`$…$`, `$$…$$`,
/// забор ```math): инлайн, блоки в цитате и списке, цены, экранирование.
const FIXTURES: [&str; 3] = ["demo", "edge", "math"];

fn fixture_md(name: &str) -> String {
    std::fs::read_to_string(format!("tests/fixtures/{name}.md")).expect("фикстура читается")
}

#[test]
fn snapshots_match() {
    for fixture in FIXTURES {
        let md = fixture_md(fixture);
        let html = md2ansi::parse_markdown(&md);
        for (name, profile) in profiles() {
            let got = render(&html, &opts_for(profile));
            let path = format!("tests/fixtures/{fixture}.{name}.ansi");
            let expected = std::fs::read_to_string(&path).unwrap_or_else(|e| {
                panic!("золотой файл {path} не читается ({e}); перегенерируй scripts/make-snapshots.sh")
            });
            assert!(
                got == expected,
                "снапшот {path} разошёлся; если изменение стилей осознанное — перегенерируй scripts/make-snapshots.sh"
            );
        }
    }
}

/// Детекция профиля из окружения (без tty — цвет выключен).
#[test]
fn color_detection_rules() {
    // прямой режим всегда детерминирован
    assert_eq!(ColorMode::Never.detect(false), Profile::Plain);
    assert_eq!(ColorMode::Always.detect(false), Profile::TrueColor);
    assert_eq!(ColorMode::C16.detect(false), Profile::C16);
    // текстовый профиль — без ANSI вообще, независимо от терминала
    assert_eq!(ColorMode::Text.detect(true), Profile::Text);
    // NO_COLOR respected
    std::env::set_var("NO_COLOR", "1");
    assert_eq!(ColorMode::Auto.detect(true), Profile::Plain);
    std::env::remove_var("NO_COLOR");
    // не-tty без CLICOLOR_FORCE — plain
    std::env::remove_var("CLICOLOR_FORCE");
    std::env::set_var("TERM", "xterm-256color");
    assert_eq!(ColorMode::Auto.detect(false), Profile::Plain);
    // tty + 256color → C256
    assert_eq!(ColorMode::Auto.detect(true), Profile::C256);
    // tty + truecolor → TrueColor
    std::env::set_var("COLORTERM", "truecolor");
    assert_eq!(ColorMode::Auto.detect(true), Profile::TrueColor);
    std::env::remove_var("COLORTERM");
    // TERM=dumb — plain даже на tty
    std::env::set_var("TERM", "dumb");
    assert_eq!(ColorMode::Auto.detect(true), Profile::Plain);
}

/// Fuzz-lite рендера: весь spec-набор прогоняется через ANSI-рендер в каждом
/// профиле — паник и зависаний быть не должно (парсер тотален, рендер тоже).
#[test]
fn all_652_examples_render_ansi_without_panic() {
    let spec = parse_examples(include_str!("commonmark-spec.json")).expect("spec json");
    for ex in &spec {
        let html = md2ansi::parse_markdown(&ex.md);
        for (_name, profile) in profiles() {
            let _ = render(&html, &opts_for(profile));
        }
    }
    for fixture in FIXTURES {
        let html = md2ansi::parse_markdown(&fixture_md(fixture));
        for width in [8usize, 13, 60] {
            for (_name, profile) in profiles() {
                let mut opts = opts_for(profile);
                opts.width = width;
                let _ = render(&html, &opts);
            }
        }
    }
}

/// Инвариант текстового профиля (вывод для встроенного просмотрщика mc):
/// ни одного escape-байта — на всём spec-наборе и фикстурах, с переносами и без.
#[test]
fn text_profile_never_emits_escapes() {
    let spec = parse_examples(include_str!("commonmark-spec.json")).expect("spec json");
    let mut docs: Vec<(String, String)> = spec
        .iter()
        .map(|ex| (format!("пример {}", ex.n), ex.md.clone()))
        .collect();
    for fixture in FIXTURES {
        docs.push((format!("фикстура {fixture}"), fixture_md(fixture)));
    }
    for (what, md) in &docs {
        let html = md2ansi::parse_markdown(md);
        for wrap in [true, false] {
            let mut opts = opts_for(Profile::Text);
            opts.wrap = wrap;
            let out = render(&html, &opts);
            assert!(
                !out.contains('\x1b'),
                "escape в текстовом профиле, {what} (wrap={wrap}): {:?}",
                &out[..out.len().min(120)]
            );
        }
    }
}

/// Математическая фикстура в режиме исходника: разметка формул дословна, и
/// перенос разрывает формулу только когда она
/// сама шире строки. Ширина перебирается от минимума до 120 колонок.
#[test]
fn math_fixture_keeps_formulas_whole() {
    use md2ansi::width::str_width;
    let html = md2ansi::parse_markdown(&fixture_md("math"));
    // (формула, отступ её контейнера): целой она обязана быть, пока сама
    // не шире доступной строки — шире ширины минус отступ
    let inline = [
        ("$ax^2 + bx + c = 0$", 0),
        ("$a^2 + b^2 = c^2$", 0),
        ("$$E = mc^2$$", 0),
        ("$\\alpha + \\beta = \\gamma$", 2),
        ("$a + b$", 0),
        ("$x$", 0),
        ("\\(\\pi r^2\\)", 0),
        ("$w^{q}$", 0),
        ("$b_1$", 0),
        ("$y_i$", 0),
        ("$X_2$", 0),
        ("$e^{x^2}$", 0),
        ("\\[ E = mc^2 \\]", 0),
        ("$$ x^2 $$", 0),
    ];
    let blocks = [
        "\\frac{-b \\pm \\sqrt{b^2 - 4ac}}{2a}",
        "(x + y)^2 = x^2 + 2xy + y^2",
        "x' = f(x'') + 42",
        "\\frac{a + b}{c}",
    ];
    for width in 8..=120usize {
        let opts = RenderOpts {
            graphics: Graphics::None,
            width,
            math: MathMode::Source,
            ..opts_for(Profile::Text)
        };
        let out = render(&html, &opts);
        assert!(!out.contains('\x1b'), "width {width}");
        let lines: Vec<&str> = out.lines().collect();
        for &(f, indent) in &inline {
            if str_width(f) + indent <= width {
                assert!(
                    lines.iter().any(|l| l.contains(f)),
                    "width {width}: формула {f:?} разорвана переносом:\n{out}"
                );
            }
        }
        // строки блока формулы — с отступом (в пункте списка он глубже),
        // целиком и без разбора, при любой ширине
        for b in blocks {
            assert!(
                lines
                    .iter()
                    .any(|l| l.starts_with("    ") && l.trim_start_matches(' ') == b),
                "width {width}: строка блока {b:?} искажена:\n{out}"
            );
        }
    }
    // цены и экранирование — обычный текст без роли формулы (без переносов,
    // чтобы сравнивать строку целиком)
    let out = render(
        &html,
        &RenderOpts {
            graphics: Graphics::None,
            wrap: false,
            math: MathMode::Source,
            ..opts_for(Profile::Text)
        },
    );
    assert!(out.contains("кофе $3 и чай $5, US$5 и CA$10."));
    assert!(out.contains("У меня есть $5 and $10 в кармане."));
    assert!(out.contains("Экранированный доллар: $5. Код-спан: $x$."));
    // скобки с пробелом и вокруг ссылки — не формулы: обычный текст
    assert!(out.contains("Не формула: ( x) и ( x ) — пробел после скобки; [x](y)"));
    // выключная пара с пробелами — формула: исходник дословно
    assert!(out.contains("\\[ E = mc^2 \\] и $$ x^2 $$"));
}

/// Та же фикстура с нарисованными формулами (текстовый профиль — тот же
/// вывод, что у mc): ни одного разделителя `$`, строки не шире терминала.
/// Что не влезло раскладкой и строкой — выходит исходником этой формулы.
#[test]
fn math_fixture_renders_within_width() {
    use md2ansi::width::str_width;
    let html = md2ansi::parse_markdown(&fixture_md("math"));
    let source = [
        "\\frac{-b \\pm \\sqrt{b^2 - 4ac}}{2a}",
        "(x + y)^2 = x^2 + 2xy + y^2",
        "x' = f(x'') + 42",
        "\\int_0^\\infty e^{-x^2}\\,dx = \\frac{\\sqrt{\\pi}}{2}",
        "\\sum_{i=1}^{n} i = \\frac{n(n+1)}{2}",
        "\\frac{a + b}{c}",
    ];
    for width in 8..=120usize {
        let opts = RenderOpts {
            graphics: Graphics::None,
            width,
            ..opts_for(Profile::Text)
        };
        let out = render(&html, &opts);
        assert!(!out.contains('\x1b'), "width {width}");
        // ни одна формула не вышла исходником (цены и код-спан — не формулы)
        for raw in [
            "$ax^2", "$a^2", "$$E", "$\\alpha", "$a + b$", "\\pi r^2", "\\[ E", "$$ x^2",
        ] {
            assert!(
                !out.contains(raw),
                "width {width}: формула {raw:?} вышла исходником:\n{out}"
            );
        }
        // у края терминала (ширина ниже 8 клеток с отступом пункта) строки
        // выходят за край и без формул — там проверяем только отсутствие паник
        if width >= 12 {
            for line in out.lines() {
                assert!(
                    str_width(line) <= width
                        || source.contains(&line.trim_start_matches("> ").trim()),
                    "width {width}: строка шире терминала: {line:?}\n{out}"
                );
            }
        }
    }
    // широкому терминалу видна раскладка, а не исходник
    let out = render(
        &html,
        &RenderOpts {
            graphics: Graphics::None,
            width: 60,
            ..opts_for(Profile::Text)
        },
    );
    assert!(out.contains("╲╱b² − 4ac") && out.contains("────"), "{out}");
    assert!(!out.contains("\\frac"), "{out}");
}

/// Границы стилей не разрывают слово и не вставляют пробелы.
#[test]
fn style_boundaries_do_not_split_words() {
    let html = md2ansi::parse_markdown(
        "Это **жирный**, `код`; a`b`c и [see the docs](http://x.y) ([см. **это**](http://z)).\n",
    );
    let opts = RenderOpts {
        graphics: Graphics::None,
        width: 100,
        ..opts_for(Profile::Text)
    };
    assert_eq!(
        render(&html, &opts),
        "Это жирный, код; abc и see the docs <http://x.y> (см. это <http://z>).\n"
    );
    // подсказка адреса — единственное место слова, где возможен перенос
    let narrow = RenderOpts {
        graphics: Graphics::None,
        width: 40,
        ..opts_for(Profile::Text)
    };
    assert_eq!(
        render(&html, &narrow),
        "Это жирный, код; abc и see the docs\n<http://x.y> (см. это <http://z>).\n"
    );
}

/// Тесты переносов и таблиц на уровне рендера.
#[test]
fn wrapping_basics() {
    let html = md2ansi::parse_markdown(&format!("{} слово", "слово ".repeat(20)));
    let out = render(&html, &opts_for(Profile::Plain));
    let lines: Vec<&str> = out.lines().collect();
    assert!(lines.len() >= 2, "длинный абзац переносится: {out:?}");
    assert!(lines.iter().all(|l| l.chars().count() <= 60 + 2));

    // --no-wrap
    let no_wrap = RenderOpts {
        graphics: Graphics::None,
        profile: Profile::Plain,
        width: 20,
        wrap: false,
        osc8: false,
        math: MathMode::Render,
        mermaid: MermaidMode::Render,
        scripts: Scripts::Unicode,
    };
    let out = render(&html, &no_wrap);
    assert_eq!(out.lines().count(), 1, "--no-wrap держит одну строку");
}
