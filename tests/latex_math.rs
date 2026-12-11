//! Сверка формул с документацией LaTeX: конструкции из справочника проходят
//! через md2ansi дословно. Источники (редакции на момент сверки, 0.7.0):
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
use md2ansi::render_terminal::{render, RenderOpts};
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

fn text(md: &str, width: usize) -> String {
    let opts = RenderOpts {
        profile: Profile::Text,
        width,
        wrap: true,
        osc8: false,
    };
    render(&html(md), &opts)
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
/// целиком; линтер и автофикс её не замечают.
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
            let txt = text(&md, 1000);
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

/// Выключные формулы: блок `$$` и забор ```math — дословная зона.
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

/// Инлайн-формула — одно слово: с приклеенным знаком она переносится только
/// целиком, а не рвётся и не оставляет знак в начале следующей строки.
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
                let out = render(
                    &html(&md),
                    &RenderOpts {
                        profile,
                        width: WIDTH,
                        wrap: true,
                        osc8: false,
                    },
                );
                assert!(out.contains(&token), "{md:?} при ширине {WIDTH}: {out:?}");
            }
        }
    }
}

/// Разделители формул — по документации LaTeX и по правилам Markdown.
///
/// LaTeX (latexref, «Math formulas»): инлайн — `\(...\)` (предпочтительно)
/// и `$...$`; выключная — `\[...\]`, окружения `displaymath` и `equation`;
/// `$$...$$` — запись plain TeX, «официально не поддерживается». В Markdown
/// приняты `$…$`, `$$…$$` и забор ```math — их md2ansi и узнаёт; правила
/// `(tex_math_dollars)` — как в `mathWith` Pandoc.
#[test]
fn delimiters() {
    use Unpaired::{DigitAfter, NoCloser, SpaceBefore};
    let math = |s: &str| format!("<code class=\"language-math\">{}</code>", esc(s));

    // Markdown: `$…$` в абзаце, `$$…$$` в абзаце и блоком, ```math
    assert!(html("корни $x_1$ и $x_2$\n").contains(&math("$x_1$")));
    assert!(html("формула $$a + b$$ в абзаце\n").contains(&math("$$a + b$$")));
    assert!(html("$$\na + b\n$$\n").contains("<pre><code class=\"language-math\">a + b\n"));
    assert!(html("```math\na + b\n```\n").contains("<pre><code class=\"language-math\">a + b\n"));

    // LaTeX: `\(...\)`, `\[...\]` и окружения md2ansi не узнаёт — это
    // обычный Markdown. Закреплено, чтобы расширение было осознанным: внутри
    // них разметка разбирается (обратные слеши-экранирования съедаются)
    let out = html("уравнение \\(a_1 + b_1\\) и \\[x \\* y \\* z\\]\n");
    assert_eq!(out, "<p>уравнение (a_1 + b_1) и [x * y * z]</p>\n");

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
