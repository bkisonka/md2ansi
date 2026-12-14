//! Сверка формул с документацией LaTeX: конструкции из справочника проходят
//! через md2ansi дословно (0.7.0) и нарисованными (0.8.0). Источники
//! (редакции на момент сверки, 0.7.0):
//!
//! * latexref.xyz — LaTeX2e unofficial reference manual, июнь 2026: разделы
//!   Math formulas, Subscripts & superscripts, Math symbols, Math functions,
//!   Math accents, Over- or under math, Spacing in math mode, Math styles,
//!   Math miscellany;
//! * Short Math Guide for LaTeX, v2.0 (AMS, 2017) — примеры к таблице
//!   окружений amsmath и разделам 3–5;
//! * amsmath User's Guide (amsldoc) — окружения align, gather, multline, split.
//!
//! md2ansi не разбирает TeX: от него требуется только узнать формулу и
//! выдать её источник как есть — в HTML и во всех профилях терминала — и не
//! принять её содержимое за разметку Markdown (`*`, `_`, `~`, `` ` ``, `<`,
//! `&`, `[…](…)`), не счесть его ошибкой линтера и не поправить автофиксом.

use md2ansi::ansi::Profile;
use md2ansi::lint::{fix, lint};
use md2ansi::math::{MathMode, Scripts};
use md2ansi::mermaid::MermaidMode;
use md2ansi::render_terminal::{render, Graphics, RenderOpts};
use md2ansi::{Mask, MdParser, Unpaired};

/// Команды LaTeX из разделов справочника: символы (Math symbols), функции,
/// акценты, интервалы, стили, надстрочные/подстрочные знаки, шрифтовые
/// переключения и команды amsmath. По одной в `$…$`.
const COMMANDS: &[&str] = &[
    "\\ ",
    "\\!",
    "\\*",
    "\\,",
    "\\:",
    "\\;",
    "\\>",
    "\\Biggl",
    "\\Biggr",
    "\\Bigl",
    "\\Bigr",
    "\\Box",
    "\\DeclareMathOperator",
    "\\DeclareMathOperator*",
    "\\Delta",
    "\\Diamond",
    "\\Doteq",
    "\\Downarrow",
    "\\Gamma",
    "\\Im",
    "\\Join",
    "\\Lambda",
    "\\Leadsto",
    "\\Leftarrow",
    "\\Leftrightarrow",
    "\\Longleftarrow",
    "\\Longleftrightarrow",
    "\\Longrightarrow",
    "\\Omega",
    "\\Phi",
    "\\Pi",
    "\\Pr",
    "\\Psi",
    "\\Re",
    "\\Rightarrow",
    "\\Sigma",
    "\\Uparrow",
    "\\Updownarrow",
    "\\Upsilon",
    "\\Vert",
    "\\Xi",
    "\\acute",
    "\\aleph",
    "\\allowbreak",
    "\\alpha",
    "\\amalg",
    "\\angle",
    "\\approx",
    "\\arccos",
    "\\arcsin",
    "\\arctan",
    "\\arg",
    "\\ast",
    "\\asymp",
    "\\backslash",
    "\\bar",
    "\\begin",
    "\\beta",
    "\\bigcap",
    "\\bigcirc",
    "\\bigcup",
    "\\biggl",
    "\\bigl",
    "\\bigm",
    "\\bigodot",
    "\\bigoplus",
    "\\bigotimes",
    "\\bigr",
    "\\bigsqcup",
    "\\bigtriangledown",
    "\\bigtriangleup",
    "\\biguplus",
    "\\bigvee",
    "\\bigwedge",
    "\\binom",
    "\\bm",
    "\\bmod",
    "\\boldmath",
    "\\boldsymbol",
    "\\bot",
    "\\bowtie",
    "\\breve",
    "\\bullet",
    "\\cap",
    "\\cdot",
    "\\cdots",
    "\\cfrac",
    "\\check",
    "\\chi",
    "\\circ",
    "\\clubsuit",
    "\\colon",
    "\\complement",
    "\\cong",
    "\\coprod",
    "\\cos",
    "\\cosh",
    "\\cot",
    "\\coth",
    "\\csc",
    "\\cup",
    "\\dagger",
    "\\dashv",
    "\\dbinom",
    "\\ddagger",
    "\\ddot",
    "\\ddots",
    "\\deg",
    "\\delta",
    "\\det",
    "\\dfrac",
    "\\diamond",
    "\\diamondsuit",
    "\\dim",
    "\\displaystyle",
    "\\div",
    "\\dot",
    "\\doteq",
    "\\dotfill",
    "\\dots",
    "\\downarrow",
    "\\ell",
    "\\emptyset",
    "\\ensuremath",
    "\\epsilon",
    "\\eqref",
    "\\equiv",
    "\\eta",
    "\\exists",
    "\\exp",
    "\\flat",
    "\\floor",
    "\\forall",
    "\\frac",
    "\\frown",
    "\\gamma",
    "\\gcd",
    "\\ge",
    "\\genfrac",
    "\\geq",
    "\\gets",
    "\\gg",
    "\\grave",
    "\\hat",
    "\\hbar",
    "\\heartsuit",
    "\\hfill",
    "\\hom",
    "\\hookleftarrow",
    "\\hookrightarrow",
    "\\hphantom",
    "\\hrulefill",
    "\\hspace",
    "\\iff",
    "\\imath",
    "\\in",
    "\\inf",
    "\\infty",
    "\\int",
    "\\iota",
    "\\jmath",
    "\\kappa",
    "\\ker",
    "\\label",
    "\\lambda",
    "\\land",
    "\\langle",
    "\\lbrace",
    "\\lbrack",
    "\\lceil",
    "\\ldots",
    "\\le",
    "\\leadsto",
    "\\left",
    "\\leftarrow",
    "\\leftharpoondown",
    "\\leftharpoonup",
    "\\leftrightarrow",
    "\\leq",
    "\\lfloor",
    "\\lg",
    "\\lhd",
    "\\lim",
    "\\liminf",
    "\\limits",
    "\\limsup",
    "\\ll",
    "\\ln",
    "\\lnot",
    "\\log",
    "\\longleftarrow",
    "\\longleftrightarrow",
    "\\longmapsto",
    "\\longrightarrow",
    "\\lor",
    "\\mapsto",
    "\\mathbb",
    "\\mathbf",
    "\\mathcal",
    "\\mathdollar",
    "\\mathfrak",
    "\\mathnormal",
    "\\mathparagraph",
    "\\mathring",
    "\\mathrm",
    "\\mathsection",
    "\\mathsf",
    "\\mathsterling",
    "\\mathstrut",
    "\\mathtt",
    "\\mathunderscore",
    "\\max",
    "\\mbox",
    "\\medspace",
    "\\mho",
    "\\mid",
    "\\middle",
    "\\min",
    "\\models",
    "\\mp",
    "\\mu",
    "\\nabla",
    "\\natural",
    "\\ne",
    "\\nearrow",
    "\\neg",
    "\\negmedspace",
    "\\negthickspace",
    "\\negthinspace",
    "\\neq",
    "\\newcommand*",
    "\\newline",
    "\\ni",
    "\\nolimits",
    "\\nonumber",
    "\\not",
    "\\notag",
    "\\notin",
    "\\nsubseteq",
    "\\nu",
    "\\nwarrow",
    "\\odot",
    "\\oint",
    "\\omega",
    "\\ominus",
    "\\operatorname",
    "\\oplus",
    "\\oslash",
    "\\otimes",
    "\\overbrace",
    "\\overleftarrow",
    "\\overleftrightarrow",
    "\\overline",
    "\\overrightarrow",
    "\\overset",
    "\\owns",
    "\\parallel",
    "\\partial",
    "\\perp",
    "\\phantom",
    "\\phi",
    "\\pi",
    "\\pm",
    "\\pmod",
    "\\prec",
    "\\preceq",
    "\\prime",
    "\\prod",
    "\\propto",
    "\\protect",
    "\\psi",
    "\\qedhere",
    "\\qquad",
    "\\quad",
    "\\rangle",
    "\\rbrace",
    "\\rbrack",
    "\\rceil",
    "\\ref",
    "\\restriction",
    "\\revemptyset",
    "\\rfloor",
    "\\rhd",
    "\\rho",
    "\\right",
    "\\rightarrow",
    "\\rightharpoondown",
    "\\rightharpoonup",
    "\\rightleftharpoons",
    "\\scriptscriptstyle",
    "\\scriptstyle",
    "\\searrow",
    "\\sec",
    "\\setminus",
    "\\sharp",
    "\\sigma",
    "\\sim",
    "\\simeq",
    "\\sin",
    "\\sinh",
    "\\smallint",
    "\\smash",
    "\\smile",
    "\\spadesuit",
    "\\sqcap",
    "\\sqcup",
    "\\sqrt",
    "\\sqsubset",
    "\\sqsubseteq",
    "\\sqsupset",
    "\\sqsupseteq",
    "\\stackrel",
    "\\star",
    "\\subset",
    "\\subseteq",
    "\\substack",
    "\\succ",
    "\\succeq",
    "\\sum",
    "\\sup",
    "\\supset",
    "\\supseteq",
    "\\surd",
    "\\swarrow",
    "\\tag",
    "\\tan",
    "\\tanh",
    "\\tau",
    "\\tbinom",
    "\\text",
    "\\textbackslash",
    "\\textnormal",
    "\\textrm",
    "\\textstyle",
    "\\tfrac",
    "\\theta",
    "\\thickmuskip",
    "\\thickspace",
    "\\thinspace",
    "\\tilde",
    "\\times",
    "\\to",
    "\\top",
    "\\triangle",
    "\\triangleleft",
    "\\triangleright",
    "\\unboldmath",
    "\\underbrace",
    "\\underline",
    "\\underset",
    "\\unlhd",
    "\\unrhd",
    "\\uparrow",
    "\\updownarrow",
    "\\upharpoonright",
    "\\uplus",
    "\\upsilon",
    "\\vDash",
    "\\vanothing",
    "\\varbigtriangledown",
    "\\varbigtriangleup",
    "\\varepsilon",
    "\\varnothing",
    "\\varphi",
    "\\varpi",
    "\\varrho",
    "\\varsigma",
    "\\vartheta",
    "\\vartriangleleft",
    "\\vartrianglelefteq",
    "\\vartriangleright",
    "\\vartrianglerighteq",
    "\\vcenter",
    "\\vdash",
    "\\vdots",
    "\\vec",
    "\\vee",
    "\\vert",
    "\\vphantom",
    "\\vspace",
    "\\wedge",
    "\\widehat",
    "\\widetilde",
    "\\wp",
    "\\wr",
    "\\xi",
    "\\xleftarrow",
    "\\xrightarrow",
    "\\zeta",
    "\\{",
    "\\|",
    "\\}",
];

/// Примеры формул из текста тех же документов — с индексами, дробями,
/// матрицами, окружениями amsmath и символами, особенными для Markdown.
const EXAMPLES: &[&str] = &[
    "(x_0+x_1)^2 \\leq (x_0)^2+(x_1)^2", "e^{-2x}", "e^{x^2}",
    "x_{i_0}", "3^{(3^3)}=3^{27}", "\\int_{x=a}^b f'(x)\\,dx = f(b)-f(a)",
    "{}_t K^2", "\\underline{x+y}", "\\overline{x+y}",
    "(1-\\underbrace{1/2)+(1/2}-1/3)", "1+1/2+\\underbrace{1/3+1/4}_{>1/2}+\\underbrace{1/5+1/6+1/7+1/8}_{>1/2}+\\cdots", "\\overbrace{x+x+\\cdots+x}^{\\mbox{\\(k\\) times}}",
    "\\overrightarrow{x+y}", "\\overleftarrow{a+b}", "\\int_0^1 f(x)\\,dx",
    "3x^{-1/2}+3^{1/2}\\,.", "\\sum_{0\\leq i<n}k^m=\\frac{n^{m+1}}{m+1}+\\mbox{lower order terms}", "\\pi=2\\cdot{\\displaystyle\\int_{x=0}^1 \\sqrt{1-x^2}\\,dx}",
    "a+(a+b)+(a+2b)+\\cdots+(a+(n-1)b)", "na+(n-1)n\\cdot\\frac{b}{2}", "a+ab+ab^2+\\cdots+ab^{n-1}",
    "\\displaystyle a\\cdot\\frac{1-b^n}{1-b}", "\\frac{\\partial^2u}{\\partial t^2} = c^2\\nabla^2u", "\\int_1^2 x^2\\,dx=7/3",
    "\\nabla^2", "a& =b+c-d\\\\\\quad +e-f\\\\ & =g+h\\\\ & =i", "a+b+c+d+e+f\\\\+i+j+k+l+m+n\\\\+o+p+q+r+s",
    "a_1=b_1+c_1\\\\a_2=b_2+c_2-d_2+e_2", "a_{11}& =b_{11}& a_{12}& =b_{12}\\\\a_{21}& =b_{21}& a_{22}& =b_{22}+c_{22}", "A = \\begin{pmatrix} a_{11} & a_{12} \\\\ a_{21} & a_{22} \\end{pmatrix}, \\qquad \\det A = a_{11} a_{22} - a_{12} a_{21}",
    "\\begin{cases} n/2 & n \\text{ even} \\\\ (n+1)/2 & n \\text{ odd} \\end{cases}", "x' = f(x'') + 42", "\\frac{num}{den}",
    "\\sqrt[3]{x+1}", "x^y_z", "y=m x",
    "k/2", "p\\mid q", "a \\ast b \\star c",
    "\\{ x \\mid x\\geq 5 \\,\\}", "\\not\\in", "\\mathbb{R}",
    "\\mathbf{v}", "\\sin^2\\theta+\\cos^2\\theta=1", "\\lim_{n\\to\\infty}\\left(1+\\frac{1}{n}\\right)^n = e",
    "f\\colon X\\to Y", "a\\colon=b", "\\over",
    "\\alpha\\beta\\gamma\\delta\\epsilon\\varepsilon\\zeta\\eta\\theta\\vartheta\\iota\\kappa\\lambda\\mu\\nu\\xi\\pi\\rho\\sigma\\tau\\upsilon\\phi\\varphi\\chi\\psi\\omega", "100\\,\\mathrm{km}", "x \\; \\text{and} \\; y",
    "\\hat{x}\\,\\tilde{y}\\,\\vec{z}", "a \\bmod b \\equiv c \\pmod{m}", "\\text{если } x>0",
    "\\text{цена } \\$5", "x \\le y \\ge z \\ne w", "\\$100",
    "50\\%", "a\\#b", "a\\_b",
    "f(x)=a_0+a_1x+a_2x^2", "\\lambda\\,\\mu\\,\\pi", "x_i^2 + y_j^2",
    "\\sum_{k=0}^{n} \\binom{n}{k} = 2^n", "\\Gamma(n) = (n-1)!", "\\hbar \\omega = E",
    "\\vec{F} = m\\vec{a}", "S = \\pi r^2", "PV = nRT",
    "e^{i\\pi} + 1 = 0", "a^2 + b^2 = c^2", "x_{1,2} = \\frac{-b \\pm \\sqrt{b^2 - 4ac}}{2a}",
    "\\begin{aligned} a &= b \\\\ c &= d \\end{aligned}", "\\sqrt{\\frac{a}{b}}", "\\left(\\frac{a}{b}\\right)^{n}",
    "|x|", "\\|A\\|", "\\langle x, y \\rangle",
    "\\lceil x \\rceil", "\\lfloor x \\rfloor", "\\{1, 2, 3\\}",
    "u \\cdot v", "a \\times b", "A \\otimes B",
    "x \\mapsto f(x)", "\\varnothing", "\\Re z",
    "\\Im z", "\\wp", "\\forall x \\, \\exists y",
    "\\neg p \\wedge q \\vee r", "x \\in A \\subseteq B", "a \\to b \\gets c",
    "f'(x) f''(x)", "\\dot{x} \\ddot{x} \\hat{x} \\check{x} \\breve{x} \\acute{x} \\grave{x} \\mathring{x} \\widetilde{x} \\widehat{x} \\bar{x}", "x ~ y",
    "a * b * c", "\\text{``q''}", "u \\& v",
    "x < y > z", "f[x](y)", "z_1 ~~ z_2",
    "e^{i\\pi}", "\\left[ \\frac{a}{b} \\right]", "x \\in \\{1, 2\\} \\setminus \\{3\\}",
    "a \\neq b \\equiv c", "n! = \\prod_{k=1}^{n} k", "\\oint_C \\vec{B} \\cdot d\\vec{l}",
    "\\max_{x \\in X} f(x) \\le \\sup f", "\\binom{n}{k} = \\frac{n!}{k!(n-k)!}", "\\log_2 x = \\frac{\\ln x}{\\ln 2}",
    "\\sqrt[3]{8} = 2", "\\begin{array}{cc} a & b \\end{array}", "\\stackrel{\\text{def}}{=}",
    "x \\overset{f}{\\mapsto} y", "\\bigl( \\frac{a}{b} \\bigr)", "\\det \\begin{vmatrix} a & b \\\\ c & d \\end{vmatrix} = ad - bc",
];

/// Так экранирует HTML сам md2ansi (`util::esc`).
fn esc(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

fn html(md: &str) -> String {
    md2ansi::parse_markdown(md)
}

fn opts(profile: Profile, width: usize, math: MathMode) -> RenderOpts {
    RenderOpts {
        graphics: Graphics::None,
        profile,
        width,
        wrap: true,
        osc8: false,
        math,
        mermaid: MermaidMode::Render,
        scripts: Scripts::Unicode,
    }
}

/// Вывод текстового профиля (тот же, что у встроенного просмотрщика mc).
fn text(md: &str, width: usize, math: MathMode) -> String {
    render(&html(md), &opts(Profile::Text, width, math))
}

fn mask(md: &str) -> Mask {
    MdParser::new().parse_with_mask(md).1
}

fn all_formulas() -> Vec<&'static str> {
    let mut all: Vec<&str> = COMMANDS.to_vec();
    all.extend_from_slice(EXAMPLES);
    all
}

/// Во всех контекстах инлайна каждая формула — один узел с источником
/// целиком; в режиме исходника (`--math=source`) вывод дословный; линтер и
/// автофикс формулу не замечают.
#[test]
fn inline_formulas_are_verbatim() {
    // (шаблон с местом формулы, разделители Markdown)
    let contexts: [(&str, &str); 6] = [
        ("Формула {} здесь.", "$"),
        ("{}", "$"),
        ("Смотри({}),далее; и \"{}\".", "$"),
        ("Формула {} здесь.", "$$"),
        ("- пункт с {} и\n  продолжение {}", "$"),
        ("> цитата с {}", "$"),
    ];
    for f in all_formulas() {
        for (tpl, delim) in contexts {
            let m = format!("{delim}{f}{delim}");
            let md = tpl.replacen("{}", &m, 2);
            let want = format!(
                "<code class=\"language-math\">{}</code>",
                esc(&format!("{delim}{f}{delim}"))
            );
            let out = html(&md);
            assert!(out.contains(&want), "{md:?} → {out}");
            let txt = text(&md, 1000, MathMode::Source);
            assert!(
                txt.contains(&format!("{delim}{f}{delim}")),
                "{md:?} → {txt:?}"
            );
            assert!(lint(&md, &mask(&md)).is_empty(), "{md:?}");
            assert_eq!(fix(&md, &mask(&md)), md, "автофикс тронул {md:?}");
        }
    }
}

/// Заголовок, ячейка таблицы, текст ссылки, жирный и курсив: формула та же.
#[test]
fn inline_formulas_in_containers() {
    for f in all_formulas() {
        let m = format!("${f}$");
        for md in [
            format!("# Заголовок с {m}\n"),
            format!("| Величина | Формула |\n|---|---|\n| площадь | {m} |\n"),
            format!("[ссылка с {m}](https://example.com/)\n"),
            format!("**жирная {m}** и *курсивная {m}*\n"),
        ] {
            if f.contains('|') && md.starts_with('|') {
                continue; // `|` в ячейке — разделитель, как учит GFM
            }
            let want = format!("<code class=\"language-math\">{}</code>", esc(&m));
            let out = html(&md);
            assert!(out.contains(&want), "{md:?} → {out}");
        }
    }
}

/// Выключные формулы: блок `$$` и забор ```math — дословная зона парсера.
#[test]
fn display_formulas_are_verbatim() {
    for f in all_formulas() {
        for (md, lead) in [
            (
                format!("$$\n{f}\n$$\n"),
                "<pre><code class=\"language-math\">",
            ),
            (
                format!("```math\n{f}\n```\n"),
                "<pre><code class=\"language-math\">",
            ),
        ] {
            if f.contains("```") {
                continue;
            }
            let want = format!("{lead}{}\n</code></pre>", esc(f));
            let out = html(&md);
            assert!(out.contains(&want), "{md:?} → {out}");
            assert!(lint(&md, &mask(&md)).is_empty(), "{md:?}");
            assert_eq!(fix(&md, &mask(&md)), md, "автофикс тронул {md:?}");
        }
    }
}

/// Инлайн-формула в режиме исходника — одно слово: с приклеенным знаком она
/// переносится только целиком, а не рвётся и не оставляет знак в начале
/// следующей строки.
#[test]
fn inline_formula_moves_to_next_line_whole() {
    const WIDTH: usize = 40;
    let prefixes = [
        "",
        "Слева текст, который занимает место, а затем ",
        "Слева длинный текст, который занимает большую часть строки, а затем вот ",
    ];
    for f in EXAMPLES {
        let token = format!("${f}$,");
        if md2ansi::width::str_width(&token) >= WIDTH {
            continue; // шире строки — режется по клеткам, отдельное правило
        }
        for prefix in prefixes {
            let md = format!("{prefix}{token} и хвост.\n");
            for profile in [Profile::Text, Profile::Plain] {
                let out = render(&html(&md), &opts(profile, WIDTH, MathMode::Source));
                assert!(out.contains(&token), "{md:?} при ширине {WIDTH}: {out:?}");
            }
        }
    }
}

/// Каждая команда корпуса — знак, а не сырая `\команда`. Сырой остаётся
/// только тот LaTeX, которому в терминале нет соответствия: преамбула,
/// служебные длины и ограничитель без пары.
#[test]
fn corpus_commands_become_signs() {
    const RAW: &[&str] = &[
        "DeclareMathOperator",
        "genfrac",
        "newcommand",
        "thickmuskip",
    ];
    // \right без \left — сломанный исходник, он читается дальше как написан
    const UNPAIRED: &[&str] = &["right"];
    for cmd in COMMANDS {
        let name = cmd.trim_start_matches('\\');
        if !name.is_ascii() || RAW.contains(&name) || UNPAIRED.contains(&name) {
            continue;
        }
        let src = if name.starts_with(char::is_alphabetic) {
            format!("{cmd}{{x}}")
        } else {
            cmd.to_string()
        };
        let out = md2ansi::math::inline(&src, Scripts::Unicode);
        assert!(!out.contains(cmd), "{src:?} осталось сырым: {out:?}");
    }
}

/// Каждый пример корпуса рисуется целиком: в выводе не остаётся команд LaTeX.
#[test]
fn examples_render_without_source_leftovers() {
    // внутри `\mbox{…}` текст берётся как написан
    const RAW: &[&str] = &["\\overbrace{x+x+\\cdots+x}^{\\mbox{\\(k\\) times}}"];
    for f in EXAMPLES {
        let out = md2ansi::math::inline(f, Scripts::Unicode);
        assert!(!out.contains('\\') || RAW.contains(f), "{f:?} → {out:?}");
        let lines = md2ansi::math::display(f, 60, Scripts::Unicode);
        assert!(
            lines.iter().all(|l| !l.contains('\\')) || RAW.contains(f),
            "{f:?} → {lines:?}"
        );
    }
}

/// Весь корпус в документе, в инлайне и блоком, на любой ширине: без паник и
/// escape-последовательностей, строки не шире терминала. Что не влезло —
/// выходит исходником этой формулы: раскладка не выдумывает потерь.
#[test]
fn whole_corpus_renders_in_documents() {
    use md2ansi::width::str_width;
    for f in all_formulas() {
        let md = format!("До ${f}$ после.\n\n$$\n{f}\n$$\n");
        for width in [8usize, 13, 20, 40, 120] {
            let out = text(&md, width, MathMode::Render);
            assert!(!out.contains('\x1b'), "{md:?} при ширине {width}");
            // строки, выходящие за край и в режиме исходника (узкий терминал,
            // отступ пункта), — не дело формул
            let as_is = text(&md, width, MathMode::Source);
            for line in out.lines() {
                assert!(
                    str_width(line) <= width
                        || f.lines().any(|l| line.contains(l))
                        || as_is.lines().any(|l| l == line),
                    "{md:?} при ширине {width}: {line:?}\n{out}"
                );
            }
        }
    }
}

/// Как выглядит нарисованная формула в документе: корни квадратного
/// уравнения — картинка с чертой дроби и корнем, по центру; индексы у суммы в
/// строке абзаца — знаками Unicode.
#[test]
fn formulas_are_drawn_in_the_document() {
    let md = "Корни $ax^2 + bx + c = 0$:\n\n$$\n\\frac{-b \\pm \\sqrt{b^2 - 4ac}}{2a}\n$$\n";
    assert_eq!(
        text(md, 40, MathMode::Render),
        concat!(
            "Корни ax² + bx + c = 0:\n\n",
            "                   ────────\n",
            "            −b ± ╲╱b² − 4ac\n",
            "           ─────────────────\n",
            "                  2a\n"
        )
    );
    // тот же исходник по требованию: `--math=source`
    assert_eq!(
        text(md, 40, MathMode::Source),
        concat!(
            "Корни $ax^2 + bx + c = 0$:\n\n",
            "    \\frac{-b \\pm \\sqrt{b^2 - 4ac}}{2a}\n"
        )
    );
    let md =
        "$$\n\\begin{pmatrix} a & b \\\\ c & d \\end{pmatrix} \\left( \\frac{1}{x} \\right)\n$$\n";
    assert_eq!(
        text(md, 30, MathMode::Render),
        "               ⎛ 1 ⎞\n         ⎛a  b⎞⎜───⎟\n         ⎝c  d⎠⎝ x ⎠\n"
    );
    // инлайн-формула в абзаце
    assert_eq!(
        text(
            "Сумма $\\sum_{k=0}^{n} k = \\frac{n(n+1)}{2}$ в тексте.\n",
            60,
            MathMode::Render
        ),
        "Сумма ∑ₖ₌₀ⁿ k = (n(n + 1))/2 в тексте.\n"
    );
}

/// Индексы в документе: у всего индекса есть знаки Unicode — он знаками
/// (`b₁`, `yᵢ`, `X₂`); хоть одного нет — запись `^` и `_`, целиком (`w^q`),
/// и вложенный индекс знаком не передаётся (`e^{x^2}` → `e^(x²)`).
#[test]
fn script_glyphs_in_the_document() {
    let md = "Длина $w^{q}$, ширина $b_1$, высота $y_i$, время $X_2$ и $e^{x^2}$.\n";
    assert_eq!(
        text(md, 60, MathMode::Render),
        "Длина w^q, ширина b₁, высота yᵢ, время X₂ и e^(x²).\n"
    );
}

/// `--ascii-indices`: для шрифтов без знаков ⁴ и ᵢ степени и индексы всегда
/// записью `^` и `_`. Выключная формула остаётся картинкой — степень над
/// базой, индекс под ней; исходник (`--math=source`) флаг не меняет.
#[test]
fn ascii_indices_in_document() {
    let ascii = |md: &str, width: usize| {
        let mut o = opts(Profile::Text, width, MathMode::Render);
        o.scripts = Scripts::Ascii;
        render(&html(md), &o)
    };
    assert_eq!(ascii("Корни $x_1$ и $x^2$.\n", 60), "Корни x_1 и x^2.\n");
    assert_eq!(
        ascii("$$\n\\frac{-b \\pm \\sqrt{b^2 - 4ac}}{2a}\n$$\n", 60)
            .lines()
            .collect::<Vec<_>>(),
        [
            "                             ╱─────────",
            "                            ╱   2",
            "                     −b ± ╲╱  b   − 4ac",
            "                    ────────────────────",
            "                             2a",
        ]
    );
    assert_eq!(
        ascii("$$\n\\sum_{k=0}^{n} k\n$$\n", 20)
            .lines()
            .collect::<Vec<_>>(),
        ["        n", "        ∑   k", "      k = 0"]
    );
    // исходник — он и есть исходник: флаг индексов его не меняет
    let src = "Корни $x_1$ и $x^2$.\n";
    let out = |scripts| {
        let mut o = opts(Profile::Text, 60, MathMode::Source);
        o.scripts = scripts;
        render(&html(src), &o)
    };
    assert_eq!(out(Scripts::Ascii), out(Scripts::Unicode));
    assert!(out(Scripts::Ascii).contains("x_1"));
}

/// В режиме `--ascii-indices` весь корпус рисуется без потерь: остатка
/// исходника не больше, чем с знаками Unicode (сырым остаётся то же, что
/// и там — преамбула и служебные длины).
#[test]
fn corpus_renders_with_ascii_indices() {
    for f in all_formulas() {
        let u = md2ansi::math::inline(f, Scripts::Unicode);
        let a = md2ansi::math::inline(f, Scripts::Ascii);
        assert!(
            a.matches('\\').count() <= u.matches('\\').count(),
            "{f:?} → {a:?}"
        );
        for line in md2ansi::math::display(f, 60, Scripts::Ascii) {
            assert!(line.chars().count() <= f.len().max(60), "{f:?} → {line:?}");
        }
    }
}

/// Разделители формул — по документации LaTeX и по правилам Markdown.
///
/// LaTeX (latexref, «Math formulas»): инлайн — `\(...\)` (предпочтительно)
/// и `$...$`; выключная — `\[...\]`, окружения `displaymath` и `equation`;
/// `$$...$$` — запись plain TeX, «официально не поддерживается». В Markdown
/// приняты `$…$`, `$$…$$` и забор ```math; правила `(tex_math_dollars)` —
/// как в `mathWith` Pandoc. Запись LaTeX — тем же парам (`bracket_delimiters`).
#[test]
fn delimiters() {
    use Unpaired::{DigitAfter, NoCloser, SpaceBefore};
    let math = |s: &str| format!("<code class=\"language-math\">{}</code>", esc(s));

    // Markdown: `$…$` в абзаце, `$$…$$` в абзаце и блоком, ```math
    assert!(html("корни $x_1$ и $x_2$\n").contains(&math("$x_1$")));
    assert!(html("формула $$a + b$$ в абзаце\n").contains(&math("$$a + b$$")));
    assert!(html("$$\na + b\n$$\n").contains("<pre><code class=\"language-math\">a + b\n"));
    assert!(html("```math\na + b\n```\n").contains("<pre><code class=\"language-math\">a + b\n"));

    // LaTeX: `\(...\)` и `\[...\]` — та же роль, содержимое дословно
    assert_eq!(
        html("уравнение \\(a_1 + b_1\\) и \\[x \\* y \\* z\\]\n"),
        format!(
            "<p>уравнение {} и {}</p>\n",
            math("\\(a_1 + b_1\\)"),
            math("\\[x \\* y \\* z\\]")
        )
    );

    // правила Pandoc: открывающий — не перед пробелом; закрывающий — первая
    // же серия `$`, не после пробела и не перед цифрой
    for literal in [
        "$ x$",               // пробел после открывающего
        "$x $",               // пробел перед закрывающим
        "$x$2",               // цифра после закрывающего
        "$$$a$$$",            // серия из трёх и больше
        "I have $5 and $10.", // цены
        "US$5 и CA$10",
    ] {
        let out = html(&format!("{literal}\n"));
        assert!(!out.contains("language-math"), "{literal:?} → {out}");
        assert!(out.contains(literal), "{literal:?} → {out}");
    }
    // формула с `\\ ` (control space) перед закрывающим — формула
    assert!(html("$\\ $ и $a\\ $\n").contains(&math("$\\ $")));

    // почему не закрылся: линтер объясняет
    let why = |s: &str| {
        let mask = mask(&format!("{s}\n"));
        mask.unclosed_dollar
            .iter()
            .map(|&(_, r, _)| r)
            .collect::<Vec<_>>()
    };
    assert_eq!(why("$x $"), vec![SpaceBefore]);
    assert_eq!(why("$x$2"), vec![DigitAfter, NoCloser]);
    assert_eq!(why("$x"), vec![NoCloser]);
    assert!(why("$x$").is_empty());
    assert_eq!(why("I have $5 and $10."), vec![SpaceBefore, NoCloser]);

    // первая серия `$` обязана закрыть: иначе формулы нет и соседние не тронуты
    assert_eq!(
        html("Цена $5 и $10, а формула $x + y$ здесь.\n"),
        format!(
            "<p>Цена $5 и $10, а формула {} здесь.</p>\n",
            math("$x + y$")
        )
    );
}

/// Запись LaTeX — `\(...\)` и `\[...\]`: та же роль, что у долларовых пар.
/// Отличия — против ложных срабатываний на экранированных скобках в тексте.
#[test]
fn bracket_delimiters() {
    let math = |s: &str| format!("<code class=\"language-math\">{}</code>", esc(s));
    // инлайн в абзаце, выключная в абзаце и блоком
    assert!(html("уравнение \\(a_1 + b_1\\)\n").contains(&math("\\(a_1 + b_1\\)")));
    assert!(html("формула \\[a + b\\] в абзаце\n").contains(&math("\\[a + b\\]")));
    assert!(html("\\[\na + b\n\\]\n").contains("<pre><code class=\"language-math\">a + b\n"));

    // чем не формула: пробел после открывающей, пусто, не закрыта — и
    // литеральные скобки вокруг ссылки
    let literal = |md: &str, want: &str| {
        let out = html(md);
        assert!(!out.contains("language-math"), "{md:?} → {out}");
        assert_eq!(out, format!("<p>{want}</p>\n"));
    };
    literal("\\( x\\)\n", "( x)");
    literal("\\(\\)\n", "()");
    literal("\\(x + y\n", "(x + y");
    literal("\\[x\\](y)\n", "[x](y)");
    literal("\\[фу\\]\\(бар\\)\n", "[фу](бар)");
    literal("\\[not a link](/foo)\n", "[not a link](/foo)");

    // внутри чего `\(` не ищем: код-спан, забор, `$…$`
    assert_eq!(html("`\\(x\\)`\n"), "<p><code>\\(x\\)</code></p>\n");
    assert!(html("```\n\\(x\\)\n```\n").contains("<pre><code>\\(x\\)\n"));
    assert!(html("$\\(x\\)$\n").contains(&math("$\\(x\\)$")));

    // отрисовка: инлайн — строкой абзаца, блок — картинкой по центру
    assert_eq!(
        text("Значение \\(x^2 + y_1\\) здесь.\n", 60, MathMode::Render),
        "Значение x² + y₁ здесь.\n"
    );
    assert_eq!(
        text("\\[\n\\frac{a}{b}\n\\]\n", 20, MathMode::Render)
            .lines()
            .collect::<Vec<_>>(),
        ["         a", "        ───", "         b"]
    );
    // исходник — как написано, с разделителями
    assert_eq!(
        text("уравнение \\(a_1\\)\n", 60, MathMode::Source),
        "уравнение \\(a_1\\)\n"
    );
    // незакрытый блок `\[` — error, автофикс ставит `\]`
    let src = "текст\n\\[\nx\n";
    let (_, mask) = MdParser::new().parse_with_mask(src);
    let issues = lint(src, &mask);
    assert_eq!(issues.len(), 1, "{issues:?}");
    assert_eq!((issues[0].line, issues[0].warn), (2, false));
    assert_eq!(md2ansi::lint::fix(src, &mask), "текст\n\\[\nx\n\\]\n");
}

/// Выключные пары `\[…\]` и `$$…$$` — симметрично: пробелы внутри
/// разрешены; на отдельной строке — картинка, в абзаце с текстом — строкой.
/// Инлайн в скобках — только вплотную: `\( x \)` — текст.
#[test]
fn display_pair_contexts() {
    // в абзаце — строкой, как инлайн-формула
    for md in [
        "Формула \\[ E = mc^2 \\] в абзаце.\n",
        "Формула $$ E = mc^2 $$ в абзаце.\n",
    ] {
        assert_eq!(
            text(md, 60, MathMode::Render),
            "Формула E = mc² в абзаце.\n",
            "{md:?}"
        );
    }
    assert_eq!(
        text("Формула \\[ E = mc^2 \\] в абзаце.\n", 60, MathMode::Source),
        "Формула \\[ E = mc^2 \\] в абзаце.\n"
    );
    // на отдельной строке — картинка: в несколько строк, одной строкой и с
    // формулой на строке открывателя
    for md in [
        "\\[\n\\frac{a}{b}\n\\]\n",
        "\\[ \\frac{a}{b} \\]\n",
        "$$\n\\frac{a}{b}\n$$\n",
        "$$ \\frac{a}{b} $$\n",
        "\\[ \\frac{a}{b}\n\\]\n",
    ] {
        assert_eq!(
            text(md, 20, MathMode::Render).lines().collect::<Vec<_>>(),
            ["         a", "        ───", "         b"],
            "{md:?}"
        );
    }
    // строгость инлайна в скобках: с пробелом после открывающей — текст
    assert_eq!(
        text("Формула \\( x \\) в абзаце.\n", 60, MathMode::Render),
        "Формула ( x ) в абзаце.\n"
    );
    // литеральные скобки вокруг ссылки — текст в обоих контекстах: якорь
    // «после закрывающей `\]` нет `(`» действует и с пробелами внутри
    assert_eq!(text("\\[x\\](y)\n", 60, MathMode::Render), "[x](y)\n");
    assert_eq!(
        text("См. \\[ x \\](y) в тексте.\n", 60, MathMode::Render),
        "См. [ x ](y) в тексте.\n"
    );
    // цена в двойных долларах — не формула, даже с пробелом перед закрывающей
    assert_eq!(text("$$5 и $$10\n", 60, MathMode::Render), "$$5 и $$10\n");
    // пустое содержимое — не формула: литеральные скобки (пример 12
    // спецификации) и пустой блок в долларах — как в 0.7.0
    assert_eq!(text("\\[ \\]\n", 60, MathMode::Render), "[ ]\n");
    assert_eq!(text("$$ $$\n", 60, MathMode::Render), "\n");
}

/// Пара, пересёкшая строки абзаца, — блок, и абзац рвётся вокруг неё.
/// Доллары и скобки ведут себя одинаково во всех четырёх контекстах: блок,
/// пара в абзаце, одна строка с текстом, незакрытая.
#[test]
fn display_pair_across_lines() {
    let picture = ["         a", "        ───", "         b"];
    // блоком становится и пара с формулой на строке открывателя: одинокая
    // `$$` закрывает её, а не открывает новый блок (в 0.7.0 — warn и error)
    for md in [
        "$$\n\\frac{a}{b}\n$$\n",
        "$$\\frac{a}{b}\n$$\n",
        "\\[\\frac{a}{b}\n\\]\n",
        "$$ \\frac{a}{b}\n$$\n",
    ] {
        assert_eq!(
            text(md, 20, MathMode::Render).lines().collect::<Vec<_>>(),
            picture,
            "{md:?}"
        );
    }
    // внутри абзаца — картинка, текст до и после — отдельные абзацы
    for md in [
        "До.\n$$\n\\frac{a}{b}\n$$\nПосле.\n",
        "До.\n$$\\frac{a}{b}\n$$\nПосле.\n",
        "До.\n\\[\\frac{a}{b}\n\\]\nПосле.\n",
    ] {
        let mut want = vec!["До.", ""];
        want.extend_from_slice(&picture);
        want.extend_from_slice(&["", "После."]);
        assert_eq!(
            text(md, 20, MathMode::Render).lines().collect::<Vec<_>>(),
            want,
            "{md:?}"
        );
    }
    // закрывающая — после текста, на своей строке исходника
    assert_eq!(
        text("До.\n$$ \\frac{a}{b}\n $$\nПосле.\n", 20, MathMode::Render)
            .lines()
            .collect::<Vec<_>>(),
        [
            "До.",
            "",
            "         a",
            "        ───",
            "         b",
            "",
            "После."
        ]
    );
    // перенос строки внутри пары — пробел, а пробел в формуле ничего не
    // значит: `x` и `y` — одна строка, как в блоке `$$ … $$`
    assert_eq!(
        text("$$ x\n y $$\n", 20, MathMode::Render)
            .lines()
            .collect::<Vec<_>>(),
        ["         xy"]
    );
    // в режиме исходника — блок с отступом, без разделителей
    assert_eq!(text("$$x = 1\n$$\n", 60, MathMode::Source), "    x = 1\n");
    // две пары в одной строке с текстом — абзац с двумя инлайн-формулами
    assert_eq!(
        text("$$x$$ текст $$y$$\n", 60, MathMode::Render),
        "x текст y\n"
    );
    // незакрытая — как в 0.7.0: error на строке открывателя, автофикс
    // дописывает закрывающую строку; закрытая пересёкшая строки — без находок
    let src = "$$\nx = 1\n";
    let (_, mask) = MdParser::new().parse_with_mask(src);
    let issues = lint(src, &mask);
    assert_eq!(issues.len(), 1, "{issues:?}");
    assert_eq!((issues[0].line, issues[0].warn), (1, false));
    assert_eq!(fix(src, &mask), "$$\nx = 1\n$$\n");
    let (_, mask) = MdParser::new().parse_with_mask("$$x = 1\n$$\n");
    assert!(lint("$$x = 1\n$$\n", &mask).is_empty());
}
