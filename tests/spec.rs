//! Главный тест соответствия: официальный spec-набор CommonMark 0.31.2
//! против порта парсера. Сравнение байт-в-байт, политика исключений — та же,
//! что в md-reader (см. test/md-editor.test.js, секция 25):
//! сырой HTML экранируется как текст — секции «HTML blocks» и «Raw HTML»
//! и 15 отдельных примеров исключены; 652 − 64 − 15 = 573.

mod support;

use support::json::parse_examples;

const HTML_SECTIONS: [&str; 2] = ["HTML blocks", "Raw HTML"];
const EXCLUDED: [u32; 15] = [
    21, 31, 201, 308, 309, 344, 475, 476, 477, 491, 494, 524, 536, 642, 643,
];

fn spec() -> Vec<support::json::SpecExample> {
    parse_examples(include_str!("commonmark-spec.json")).expect("spec json разбирается")
}

fn is_skipped(ex: &support::json::SpecExample) -> bool {
    HTML_SECTIONS.contains(&ex.section.as_str()) || EXCLUDED.contains(&ex.n)
}

#[test]
fn spec_suite_structure() {
    let all = spec();
    assert_eq!(all.len(), 652, "полный размер spec-набора 0.31.2");
    let tested = all.iter().filter(|e| !is_skipped(e)).count();
    assert_eq!(tested, 573, "число тестируемых примеров после исключений");
}

#[test]
fn commonmark_0312_conformance() {
    let all = spec();
    let mut passed = 0u32;
    let mut failed: Vec<u32> = Vec::new();
    for ex in &all {
        if is_skipped(ex) {
            continue;
        }
        let got = md2ansi::parse_markdown(&ex.md);
        if got == ex.html {
            passed += 1;
        } else {
            failed.push(ex.n);
        }
    }
    let tested = 573;
    if failed.len() > 12 {
        println!(
            "CommonMark 0.31.2: {passed}/{tested} (показаны первые 12 провалов из {}): {:?}…",
            failed.len(),
            &failed[..12]
        );
    } else {
        println!("CommonMark 0.31.2: {passed}/{tested} (провалено: {failed:?})");
    }
    if std::env::var("MD2ANSI_REPORT").is_ok() {
        let all = spec();
        let mut by_section: Vec<(String, usize, usize)> = Vec::new();
        for ex in &all {
            if is_skipped(ex) {
                continue;
            }
            let ok = !failed.contains(&ex.n);
            match by_section.iter_mut().find(|(s, _, _)| s == &ex.section) {
                Some(e) => {
                    e.1 += 1;
                    if ok {
                        e.2 += 1;
                    }
                }
                None => by_section.push((ex.section.clone(), 1, usize::from(ok))),
            }
        }
        println!("-- по секциям (пройдено/всего):");
        for (s, total, ok) in by_section {
            println!("   {ok:>3}/{total:<3} {s}");
        }
    }
    assert_eq!(passed, tested, "проваленные примеры: {failed:?}");
}

/// Fuzz-lite: весь spec-набор (включая исключённые примеры) прогоняется через
/// парсер — парсер тотален, паник и зависаний быть не должно.
#[test]
fn all_652_examples_render_without_panic() {
    let all = spec();
    for ex in &all {
        let _ = md2ansi::parse_markdown(&ex.md);
    }
}

/// Отладка одного примера: MD2ANSI_EXAMPLE=42 cargo test --test spec debug_example
/// печатает вход, ожидание и фактический вывод.
#[test]
fn debug_example() {
    let num: u32 = match std::env::var("MD2ANSI_EXAMPLE") {
        Ok(v) => v.parse().expect("MD2ANSI_EXAMPLE — номер примера"),
        Err(_) => return,
    };
    let ex = spec()
        .into_iter()
        .find(|e| e.n == num)
        .expect("пример найден");
    let got = md2ansi::parse_markdown(&ex.md);
    println!("== пример {} ({})\n-- md   = {:?}", ex.n, ex.section, ex.md);
    println!("-- html = {:?}", ex.html);
    println!("-- got  = {:?}", got);
    println!("-- совпало: {}", got == ex.html);
}

/// Список проваленных примеров с секциями: MD2ANSI_FAILS=1 cargo test --test spec list_fails
#[test]
fn list_fails() {
    if std::env::var("MD2ANSI_FAILS").is_err() {
        return;
    }
    let all = spec();
    for ex in &all {
        if is_skipped(ex) {
            continue;
        }
        let got = md2ansi::parse_markdown(&ex.md);
        if got != ex.html {
            println!(
                "{} [{}] {:?} → {:?}≠{:?}",
                ex.n, ex.section, ex.md, got, ex.html
            );
        }
    }
}
