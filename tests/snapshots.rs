//! Снапшот-тесты ANSI-рендера: фикстуры × пять профилей цвета.
//! Золотые файлы перегенерируются scripts/make-snapshots.sh после
//! осознанного изменения стилей (палитра — константы в src/ansi.rs).

use md2ansi::ansi::{ColorMode, Profile};
use support::json::parse_examples;

mod support;
use md2ansi::render_terminal::{render, RenderOpts};

fn opts_for(profile: Profile) -> RenderOpts {
    RenderOpts {
        profile,
        width: 60,
        wrap: true,
        osc8: false,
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

#[test]
fn snapshots_match() {
    for fixture in ["demo", "edge"] {
        let md = std::fs::read_to_string(format!("tests/fixtures/{fixture}.md"))
            .expect("фикстура читается");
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
}

/// Инвариант текстового профиля (вывод для встроенного просмотрщика mc):
/// ни одного escape-байта — на всём spec-наборе, с переносами и без.
#[test]
fn text_profile_never_emits_escapes() {
    let spec = parse_examples(include_str!("commonmark-spec.json")).expect("spec json");
    for ex in &spec {
        let html = md2ansi::parse_markdown(&ex.md);
        for wrap in [true, false] {
            let mut opts = opts_for(Profile::Text);
            opts.wrap = wrap;
            let out = render(&html, &opts);
            assert!(
                !out.contains('\x1b'),
                "escape в текстовом профиле, пример {} (wrap={wrap}): {:?}",
                ex.n,
                &out[..out.len().min(120)]
            );
        }
    }
}

/// Границы стилей не разрывают слово и не вставляют пробелы.
#[test]
fn style_boundaries_do_not_split_words() {
    let html = md2ansi::parse_markdown(
        "Это **жирный**, `код`; a`b`c и [see the docs](http://x.y) ([см. **это**](http://z)).\n",
    );
    let opts = RenderOpts {
        width: 100,
        ..opts_for(Profile::Text)
    };
    assert_eq!(
        render(&html, &opts),
        "Это жирный, код; abc и see the docs <http://x.y> (см. это <http://z>).\n"
    );
    // подсказка адреса — единственное место слова, где возможен перенос
    let narrow = RenderOpts {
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
        profile: Profile::Plain,
        width: 20,
        wrap: false,
        osc8: false,
    };
    let out = render(&html, &no_wrap);
    assert_eq!(out.lines().count(), 1, "--no-wrap держит одну строку");
}
