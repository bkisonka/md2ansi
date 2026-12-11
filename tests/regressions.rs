//! Регрессии из аудита: каждая находка воспроизводилась на живом
//! бинарнике до правки и не должна возвращаться. Здесь — сквозные проверки
//! через публичный API; тонкие места продублированы юнит-тестами в модулях.

use std::io::Write;
use std::process::{Command, Stdio};

use md2ansi::ansi::Profile;
use md2ansi::math::{MathMode, Scripts};
use md2ansi::render_terminal::{render, RenderOpts};
use md2ansi::width::str_width;
use md2ansi::MdParser;

fn render_md(md: &str, profile: Profile, width: usize) -> String {
    render(
        &MdParser::new().parse(md),
        &RenderOpts {
            profile,
            width,
            wrap: true,
            osc8: false,
            math: MathMode::Render,
            scripts: Scripts::Unicode,
        },
    )
}

fn render_osc8(md: &str, profile: Profile) -> String {
    render(
        &MdParser::new().parse(md),
        &RenderOpts {
            profile,
            width: 60,
            wrap: true,
            osc8: true,
            math: MathMode::Render,
            scripts: Scripts::Unicode,
        },
    )
}

fn lint_and_fix(md: &str) -> (Vec<String>, String) {
    let parser = MdParser::new();
    let (_, mask) = parser.parse_with_mask(md);
    (
        md2ansi::lint::lint(md, &mask)
            .iter()
            .map(|i| format!("{}: {}", i.line, i.msg))
            .collect(),
        md2ansi::lint::fix(md, &mask),
    )
}

/// Запуск бинарника с текстом на stdin — то, как его зовёт читатель.
fn cli(args: &[&str], input: &[u8]) -> (Option<i32>, String) {
    let mut child = Command::new(env!("CARGO_BIN_EXE_md2ansi"))
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("бинарник запускается");
    child
        .stdin
        .as_mut()
        .expect("stdin открыт")
        .write_all(input)
        .expect("ввод пишется");
    let out = child.wait_with_output().expect("процесс завершается");
    (
        out.status.code(),
        String::from_utf8_lossy(&out.stdout).to_string(),
    )
}

/// `\` перед не-ASCII в определении ссылки резал двухбайтовый символ по байтам
/// и паниковал во всех режимах (`[a]: /u\ж`).
#[test]
fn escaped_multibyte_in_link_defs() {
    let src = "[a]: /u\\ж\n\n[a]\n";
    let (_, fixed) = lint_and_fix(src);
    assert!(fixed.contains("[a]: /u\\ж"));
    assert_eq!(
        render_md(src, Profile::Text, 60),
        "a </u%5C%D0%B6>\n",
        "ссылка разрешается, слеш остаётся литералом"
    );
    // через CLI: раньше — паника blocks.rs:565 с кодом 101
    for args in [&["--color=text"][..], &["--lint"], &["--fix"], &["--html"]] {
        let (code, _) = cli(args, src.as_bytes());
        assert!(code.is_some_and(|c| c <= 1), "{args:?}: код {code:?}");
    }
}

/// `strip_escape_pairs` шагал по байтам: `\` перед кириллицей ронял --lint,
/// а формула `$a\ж$` — даже обычный рендер.
#[test]
fn strip_escape_pairs_survives_multibyte() {
    let src = "x $a\\ж$ y\n";
    assert_eq!(render_md(src, Profile::Text, 60), "x aж y\n");
    for args in [&["--lint"][..], &["--fix"], &["--color=text"]] {
        let (code, _) = cli(args, src.as_bytes());
        assert!(code.is_some_and(|c| c <= 1), "{args:?}: код {code:?}");
    }
}

/// Text — «ни одного escape-байта»; `--osc8` этого не отменяет и не дублирует
/// адрес: ссылка выходила и гиперссылкой, и подсказкой.
#[test]
fn text_profile_never_emits_escapes_with_osc8() {
    let out = render_osc8("[x](https://e.com/a)\n", Profile::Text);
    assert!(!out.contains('\x1b'), "{out:?}");
    assert_eq!(out, "x <https://e.com/a>\n");
    let (code, out) = cli(&["--color=text", "--osc8"], b"[x](https://e.com/a)\n");
    assert_eq!(code, Some(0));
    assert!(!out.contains('\x1b'), "{out:?}");
}

/// Значения атрибутов парсер экранирует как текст: без раскрытия entity
/// протекали в вывод (`[img: a &amp; b]`) и ломали адрес гиперссылки.
#[test]
fn entities_do_not_leak_into_links_and_alts() {
    let md = "![a & b](/i.png) [x](/a?b=1&c=2)\n";
    assert_eq!(
        render_md(md, Profile::Text, 60),
        "[img: a & b] x </a?b=1&c=2>\n"
    );
    let out = render_osc8("[x](/a?b=1&c=2)\n", Profile::C256);
    assert!(out.contains("\x1b]8;;/a?b=1&c=2\x1b\\"), "{out:?}");
    assert!(!out.contains("&amp;"), "{out:?}");
}

/// Граница стилей ровно на правом краю давала строку на клетку шире ширины.
/// Таблиц здесь нет: у рамки свой несжимаемый минимум (1 + ncols·(3 + 2)
/// клеток), и в 8 клеток двухколоночная таблица не влезает by design —
/// таблицы проверяются отдельно, на ширинах, где это осмысленно.
#[test]
fn lines_never_exceed_width() {
    for width in [8usize, 10, 16, 40] {
        for md in [
            "aaaaaaaaaa*bb*\n",
            "aaaaaaaaaa**bb** cc\n",
            "*aaaaaaaaaa* b\n",
            "`aaaaaaaaaa` b\n",
            "- aaaaaaaaaa`bb`\n",
            "> aaaaaaaaaa*bb*\n",
            "> > aaaaaaaaaa`bb`\n",
        ] {
            for profile in [Profile::Text, Profile::Plain, Profile::C256] {
                for line in render_md(md, profile, width).lines() {
                    // в профилях с SGR ширина считается по тексту без escape-кодов
                    let visible = if profile == Profile::Text {
                        line.to_string()
                    } else {
                        strip_sgr(line)
                    };
                    assert!(
                        str_width(&visible) <= width,
                        "{md:?} @ {width}: {visible:?} — {}",
                        str_width(&visible)
                    );
                }
            }
        }
    }
}

fn strip_sgr(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut rest = line;
    while let Some(at) = rest.find('\x1b') {
        out.push_str(&rest[..at]);
        match rest[at..].find('m') {
            Some(end) => rest = &rest[at + end + 1..],
            None => {
                rest = "";
                break;
            }
        }
    }
    out.push_str(rest);
    out
}

/// Сжатие колонок сдавалось на первой колонке, дошедшей до минимума: таблица
/// выходила вдвое шире поля.
#[test]
fn wide_tables_fit_the_field() {
    let six = "| c0 | c1 | c2 | c3 | c4 | c5 |\n|---|---|---|---|---|---|\n\
               | aaaa | bbbb | cccc | dddd | eeee | ffff |\n";
    for line in render_md(six, Profile::Text, 20).lines() {
        assert!(str_width(line) <= 28, "{line:?} — {}", str_width(line));
    }
    let mut eight = String::from("|");
    for i in 0..8 {
        eight.push_str(&format!(" c{i} |"));
    }
    eight.push_str("\n|");
    for _ in 0..8 {
        eight.push_str("---|");
    }
    eight.push_str("\n|");
    for _ in 0..8 {
        eight.push_str(" xxxxxxxxxxxxxxxxxxxx |");
    }
    eight.push('\n');
    for line in render_md(&eight, Profile::Text, 40).lines() {
        assert!(str_width(line) <= 40, "{} клеток", str_width(line));
    }
}

/// Пустая цитата оставляла после себя лишнюю пустую строку.
#[test]
fn empty_quote_is_not_a_blank_block() {
    assert_eq!(
        render_md("a\n\n>\n\nb\n", Profile::Text, 60),
        render_md("a\n\nb\n", Profile::Text, 60)
    );
}

/// Код-спан, пересекающий строки, — законная разметка: линтер не считает его
/// кавычки нечётными, а `--fix` не дописывает пару (правка меняла смысл
/// документа: `<code>a b</code>` → `<code>a</code> b<code>…`).
#[test]
fn multiline_code_span_survives_lint_and_fix() {
    let src = "пример:\n`a\nb` конец\n";
    let (issues, fixed) = lint_and_fix(src);
    assert!(issues.is_empty(), "{issues:?}");
    assert_eq!(fixed, src, "автофикс не трогает законный код-спан");
    // а незакрытый однострочный — по-прежнему находка и по-прежнему чинится
    let (issues, fixed) = lint_and_fix("a `b\n");
    assert_eq!(issues.len(), 1, "{issues:?}");
    assert_eq!(fixed, "a `b`\n");
}

/// Однотиретный аргумент — флаг, а не имя файла: `-x` давал «No such file»
/// вместо «неизвестный флаг»; файл с таким именем задаётся как `./-x`.
#[test]
fn single_dash_args_are_flags() {
    let (code, _) = cli(&["-x"], b"");
    assert_eq!(code, Some(1));
    let out = Command::new(env!("CARGO_BIN_EXE_md2ansi"))
        .arg("-x")
        .output()
        .expect("бинарник запускается");
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("неизвестный флаг «-x»"), "{err}");
    // «-» — по-прежнему stdin, -h и -V — по-прежнему флаги
    let (code, out) = cli(&["--color=text", "-"], b"# t\n");
    assert_eq!((code, out.as_str()), (Some(0), "t\n=\n"));
    let (code, _) = cli(&["-V"], b"");
    assert_eq!(code, Some(0));
}

/// `--fix --write` сообщает, какой файл перезаписан, и молчит, если править
/// было нечего: молчаливая перезапись — плохой сюрприз.
#[test]
fn fix_write_reports_what_it_wrote() {
    let dir = std::env::temp_dir().join(format!("md2ansi-write-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("doc.md");
    std::fs::write(&file, "#нет\n").unwrap();
    let run = || {
        Command::new(env!("CARGO_BIN_EXE_md2ansi"))
            .args(["--fix", "--write"])
            .arg(&file)
            .output()
            .expect("бинарник запускается")
    };
    let out = run();
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "# нет\n");
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("doc.md: правки записаны"), "{err}");
    // второй прогон: чинить нечего — тишина
    let out = run();
    assert_eq!(out.status.code(), Some(0));
    assert!(
        out.stderr.is_empty(),
        "{:?}",
        String::from_utf8_lossy(&out.stderr)
    );
    std::fs::remove_dir_all(&dir).ok();
}

/// «Незакрытый блок кода» — на строке открывателя: раньше номер брался из
/// `lines.len()` и при хвостовом переводе строки указывал на строку, которой
/// в файле нет.
#[test]
fn unclosed_fence_reports_its_opener() {
    let (issues, _) = lint_and_fix("```js\ncode\n");
    assert_eq!(issues, vec!["1: Незакрытый блок кода".to_string()]);
    let (issues, _) = lint_and_fix("x\n\n> ```\n> код\n");
    assert_eq!(issues, vec!["3: Незакрытый блок кода".to_string()]);
}
