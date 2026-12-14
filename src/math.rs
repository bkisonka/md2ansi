//! Отрисовка формул LaTeX в текст терминала — без внешних программ и крейтов.
//!
//! md2ansi не верстает формулы как TeX: клетки терминала не дают ни шрифтов,
//! ни размеров. Он переводит запись LaTeX в Unicode с двумерной раскладкой —
//! настолько, насколько терминал позволяет:
//!
//! * выключная формула (блок `$$`, забор `math`) раскладывается по строкам:
//!   у дроби числитель над чертой, знаменатель под ней; у корня черта сверху;
//!   индексы и степени, у которых нет Unicode-знаков, встают над и под базу;
//!   у больших операторов пределы сверху и снизу; `\left(…\right)`
//!   растягиваются на высоту содержимого;
//! * инлайн-формула — строка абзаца: `x²`, `x₁`, `a/b`, `√(…)`;
//! * что не разобралось, остаётся как написано (`\foo`) — формула не теряется.
//!
//! Интервалы расставляются по правилам TeX (классы атомов), а не по пробелам
//! исходника: `a+b` и `a + b` дают одно и то же.

use crate::width::str_width;

/* ===== Открытая часть ===== */

/// Формулы в документе: нарисованные раскладкой или исходник LaTeX как есть.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MathMode {
    Render,
    Source,
}

impl MathMode {
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "render" => Some(Self::Render),
            "source" => Some(Self::Source),
            _ => None,
        }
    }
}

/// Надстрочные и подстрочные знаки Unicode. Не каждый моноширинный шрифт
/// содержит `⁴` и `ᵢ`, а терминал не сообщает, что глифа не оказалось: на
/// таком шрифте индексы лучше оставлять в записи `^` и `_`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scripts {
    /// есть глиф — знак Unicode, нет — `^` и `_`
    Unicode,
    /// всегда `x^2`, `y_1`
    Ascii,
}

/// Инлайн-формула: одна строка.
pub fn inline(src: &str, scripts: Scripts) -> String {
    linear_grid(&parse_grid(src, scripts))
}

/// Выключная формула: строки раскладки, не шире `width` клеток. Шире —
/// одна строка (`inline`), а если и она не влезает — исходник как есть.
/// Пустая строка в исходнике делит блок на отдельные формулы. Индекс без
/// глифов (или в режиме `Ascii`) встаёт над и под базой — раскладка глифов
/// не требует.
pub fn display(src: &str, width: usize, scripts: Scripts) -> Vec<String> {
    let parts = split_formulas(src);
    let mut out = Vec::new();
    for (k, part) in parts.iter().enumerate() {
        if k > 0 {
            out.push(String::new());
        }
        out.extend(display_one(part, width, scripts));
    }
    out
}

fn display_one(src: &str, width: usize, scripts: Scripts) -> Vec<String> {
    let rows = parse_grid(src, scripts);
    let lines: Vec<String> = grid_box(&rows)
        .lines
        .iter()
        .map(|l| l.trim_end().to_string())
        .collect();
    let w = lines.iter().map(|l| str_width(l)).max().unwrap_or(0);
    if w <= width {
        return lines;
    }
    let lin = linear_grid(&rows);
    if str_width(&lin) <= width {
        return vec![lin];
    }
    src.lines().map(str::to_string).collect()
}

/// Разделение по пустым строкам (строка из одних пробелов — тоже пустая).
fn split_formulas(src: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut start = 0;
    let mut at = 0;
    for line in src.split('\n') {
        if line.trim().is_empty() {
            if start < at {
                out.push(&src[start..at]);
            }
            start = at + line.len() + 1;
        }
        at += line.len() + 1;
    }
    if start < src.len() {
        out.push(&src[start..]);
    }
    if out.is_empty() {
        out.push("");
    }
    out
}

/* ===== Синтаксическое дерево ===== */

/// Класс атома — им TeX распоряжает интервалы.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Class {
    Ord,
    Op,
    Bin,
    Rel,
    Open,
    Close,
    Punct,
}
use Class::*;

#[derive(Debug)]
enum Node {
    Sym {
        text: String,
        cls: Class,
        /// оператор, у которого индексы — пределы сверху и снизу (∑, lim)
        lim: bool,
    },
    /// прямой текст (`\text{…}`) или имя оператора
    Text(String, Class),
    /// явный интервал: `\,` `\quad` …
    Space(usize),
    /// группа `{…}`: несколько узлов как один атом
    Row(Vec<Node>),
    /// узлы вплотную (штрихи у базы)
    Glue(Vec<Node>),
    Scripts {
        base: Box<Node>,
        sup: Option<Box<Node>>,
        sub: Option<Box<Node>>,
        limits: bool,
        /// в исходнике индекс стоит раньше степени (`x_i^2`) — в строке так и
        /// выходится: `xᵢ²`
        sub_first: bool,
        /// знаки Unicode для степени и индекса; None — глифов нет (хоть у
        /// одного знака) или режим `Scripts::Ascii`. Решается при разборе
        up: Option<String>,
        down: Option<String>,
    },
    Frac(Box<Node>, Box<Node>),
    Binom(Box<Node>, Box<Node>),
    Sqrt {
        index: Option<Box<Node>>,
        rad: Box<Node>,
        /// показатель корня знаком Unicode (`⁵√x`), если для него есть глифы
        up: Option<String>,
    },
    Delim {
        left: Option<&'static str>,
        right: Option<&'static str>,
        inner: Box<Node>,
    },
    Table {
        env: Env,
        rows: Vec<Vec<Vec<Node>>>,
    },
    Accent(char, Box<Node>),
    Line {
        over: bool,
        base: Box<Node>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Env {
    Matrix,
    Paren,
    Bracket,
    Brace,
    Vert,
    VertVert,
    Cases,
    Align,
    Gather,
    EqnArray,
    Array,
    Substack,
    Plain,
}

fn env_of(name: &str) -> Env {
    // `*` внутри имени даёт ∗ — на вид окружения не влияет
    let name = name.trim_end_matches('*').trim_end_matches('∗');
    match name {
        "matrix" | "smallmatrix" => Env::Matrix,
        "pmatrix" | "psmallmatrix" => Env::Paren,
        "bmatrix" => Env::Bracket,
        "Bmatrix" => Env::Brace,
        "vmatrix" => Env::Vert,
        "Vmatrix" => Env::VertVert,
        "cases" | "dcases" | "rcases" | "dcases*" | "rcases*" => Env::Cases,
        "align" | "aligned" | "align*" | "alignat" | "alignedat" | "alignat*" | "flalign"
        | "flalign*" | "split" | "equation" | "equation*" | "displaymath" | "math" => Env::Align,
        "gather" | "gathered" | "gather*" | "multline" | "multline*" => Env::Gather,
        "eqnarray" | "eqnarray*" => Env::EqnArray,
        "array" | "darray" => Env::Array,
        _ => Env::Plain,
    }
}

fn env_delims(env: Env) -> (Option<&'static str>, Option<&'static str>) {
    match env {
        Env::Paren => (Some("("), Some(")")),
        Env::Bracket => (Some("["), Some("]")),
        Env::Brace => (Some("{"), Some("}")),
        Env::Vert => (Some("|"), Some("|")),
        Env::VertVert => (Some("‖"), Some("‖")),
        Env::Cases => (Some("{"), None),
        _ => (None, None),
    }
}

fn class(n: &Node) -> Class {
    match n {
        Node::Sym { cls, .. } => *cls,
        Node::Text(_, c) => *c,
        Node::Scripts { base, .. } | Node::Line { base, .. } => class(base),
        _ => Ord,
    }
}

fn is_empty(n: &Node) -> bool {
    match n {
        Node::Row(ns) | Node::Glue(ns) => ns.iter().all(is_empty),
        Node::Space(0) => true,
        Node::Scripts { base, sup, sub, .. } => is_empty(base) && sup.is_none() && sub.is_none(),
        _ => false,
    }
}

/* ===== Лексика ===== */

#[derive(Debug, Clone, PartialEq)]
enum Tok {
    Cmd(String),
    Ch(char),
    /// сырой текст аргумента — с пробелами
    Text(String),
    /// имя оператора (`\operatorname{…}`)
    OpText(String),
    Brace,
    EBrace,
    Sup,
    Sub,
    Amp,
    NewRow,
}

/// Команды с текстовым аргументом: содержимое берётся как есть.
/// `mathrm`/`mathit`/`mathbf` здесь не место: их аргумент — математика
/// (`\mathbf{x^2+\alpha}` печатается знаками, а не литералом `x^2+\alpha`)
const TEXT_CMDS: &[&str] = &[
    "text",
    "textrm",
    "textbf",
    "textit",
    "textsf",
    "texttt",
    "textnormal",
    "textsc",
    "textup",
    "textmd",
    "textsl",
    "mbox",
    "mathsf",
    "mathtt",
];

/// Декларации без показа: пропускается только токен команды — их группа,
/// если стоит, это обычное содержимое (`\displaystyle{A}=B` печатает `A = B`,
/// а не съедает группу).
const SKIP_CMDS: &[&str] = &[
    "notag",
    "nonumber",
    "allowbreak",
    "displaystyle",
    "textstyle",
    "scriptstyle",
    "scriptscriptstyle",
    "limits",
    "nolimits",
    "noindent",
    "mathstrut",
    "qedhere",
    "relax",
    "nobreak",
    "hline",
    "boldmath",
    "unboldmath",
    "protect",
    "cal",
    "frak",
];

/// Команды без показа, у которых есть СВОЯ группа: с токеном уходит и она
/// (`\label{x}` не оставляет в формуле скобок).
const SKIP_ARG_CMDS: &[&str] = &["label", "tag", "phantom", "hphantom", "vphantom"];

/// Команды, у которых `*` после имени — часть записи (`\operatorname*`):
/// у прочих звёздочка — следующий токен (`\alpha*2` даёт `α ∗ 2`)
fn supports_star(name: &str) -> bool {
    name == "operatorname" || name == "hspace"
}

/// Глубина вложенности, после которой группа читается как литерал.
const MAX_DEPTH: usize = 64;

/// Лексер считает знаки: токену нужна его позиция в исходнике.
struct Lexer<'a> {
    it: std::iter::Peekable<std::str::Chars<'a>>,
    at: usize,
}

impl Lexer<'_> {
    fn next(&mut self) -> Option<char> {
        let c = self.it.next();
        if c.is_some() {
            self.at += 1;
        }
        c
    }

    fn peek(&mut self) -> Option<&char> {
        self.it.peek()
    }
}

/// Токены с позициями: `[from, to)` в знаках и был ли перед токеном пробел.
struct Toks {
    items: Vec<Tok>,
    from: Vec<usize>,
    to: Vec<usize>,
    spaced: Vec<bool>,
}

fn tokenize(src: &str) -> Toks {
    let mut lx = Lexer {
        it: src.chars().peekable(),
        at: 0,
    };
    let mut t = Toks {
        items: Vec::new(),
        from: Vec::new(),
        to: Vec::new(),
        spaced: Vec::new(),
    };
    // перед следующим токеном в исходнике был пробел
    let mut ws = false;
    while let Some(c) = lx.next() {
        let from = lx.at - 1;
        let mut tok = None;
        match c {
            '\\' => match lx.next() {
                None => break,
                Some('\\') => {
                    if lx.peek() == Some(&'*') {
                        lx.next();
                    }
                    tok = Some(Tok::NewRow);
                }
                Some(l) if l.is_ascii_alphabetic() => {
                    let mut name = String::from(l);
                    while lx.peek().is_some_and(|c| c.is_ascii_alphabetic()) {
                        name.push(lx.next().unwrap());
                    }
                    // звёздочка после имени — только у поддерживающих её
                    // команд: иначе `\alpha*2` терял `∗`
                    if lx.peek() == Some(&'*') && supports_star(&name) {
                        lx.next();
                    }
                    if name == "operatorname" {
                        tok = Some(Tok::OpText(raw_group(&mut lx)));
                    } else if TEXT_CMDS.contains(&name.as_str()) {
                        tok = Some(Tok::Text(raw_group(&mut lx)));
                    } else if name == "cr" {
                        tok = Some(Tok::NewRow);
                    } else if SKIP_ARG_CMDS.contains(&name.as_str()) {
                        // своя группа уходит вместе с командой
                        if lx.peek() == Some(&'{') {
                            raw_group(&mut lx);
                        }
                    } else if SKIP_CMDS.contains(&name.as_str()) {
                        // декларация: только токен, группа остаётся содержимым
                    } else {
                        tok = Some(Tok::Cmd(name));
                    }
                }
                Some(o) => tok = Some(Tok::Cmd(o.to_string())),
            },
            // комментарий — до конца строки
            '%' => {
                while lx.peek().is_some_and(|c| *c != '\n') {
                    lx.next();
                }
            }
            '{' => tok = Some(Tok::Brace),
            '}' => tok = Some(Tok::EBrace),
            '^' => tok = Some(Tok::Sup),
            '_' => tok = Some(Tok::Sub),
            '&' => tok = Some(Tok::Amp),
            '~' => tok = Some(Tok::Cmd(" ".into())),
            c if c.is_whitespace() => ws = true,
            c => tok = Some(Tok::Ch(c)),
        }
        if let Some(tok) = tok {
            t.items.push(tok);
            t.from.push(from);
            t.to.push(lx.at);
            t.spaced.push(ws);
            ws = false;
        }
    }
    t
}

/// Аргумент команды как сырой текст: `{…}` с вложенностью или один символ.
fn raw_group(lx: &mut Lexer<'_>) -> String {
    while lx.peek().is_some_and(|c| c.is_whitespace()) {
        lx.next();
    }
    if lx.peek() != Some(&'{') {
        return lx.next().map(String::from).unwrap_or_default();
    }
    lx.next();
    let mut depth = 1usize;
    let mut out = String::new();
    while let Some(c) = lx.next() {
        if c == '\\' {
            out.push(c);
            out.extend(lx.next());
            continue;
        }
        match c {
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    break;
                }
            }
            _ => {}
        }
        out.push(c);
    }
    out
}

/* ===== Разбор ===== */

#[derive(Debug, Clone, Copy, PartialEq)]
enum Stop {
    Brace,
    Bracket,
    Right,
    Env,
    /// тело `\substack{…}`: строки и клетки до закрывающей скобки
    EnvBrace,
}

/// строки таблицы — клетки; клетка — узлы
type Grid = Vec<Vec<Vec<Node>>>;

fn parse_grid(src: &str, scripts: Scripts) -> Grid {
    let mut p = Parser {
        toks: tokenize(src),
        src: src.to_string(),
        pos: 0,
        depth: 0,
        begins: 0,
        scripts,
    };
    p.grid()
}

struct Parser {
    toks: Toks,
    src: String,
    pos: usize,
    depth: usize,
    /// глубина вложенных `\begin`
    begins: usize,
    scripts: Scripts,
}

fn sym(text: impl Into<String>, cls: Class) -> Node {
    Node::Sym {
        text: text.into(),
        cls,
        lim: false,
    }
}

fn ch_node(c: char) -> Node {
    let cls = match c {
        '+' | '-' | '*' => Bin,
        '=' | '<' | '>' | ':' => Rel,
        ',' | ';' => Punct,
        '(' | '[' => Open,
        ')' | ']' => Close,
        _ => Ord,
    };
    let text = match c {
        '-' => "−",
        '*' => "∗",
        _ => return sym(c.to_string(), cls),
    };
    sym(text, cls)
}

/// Чужой ограничитель в несбалансированном исходнике — как текст.
fn stop_literal(t: &Tok) -> Node {
    match t {
        Tok::EBrace => ch_node('}'),
        Tok::Amp => sym("&", Ord),
        Tok::NewRow => Node::Space(1),
        Tok::Ch(']') => ch_node(']'),
        Tok::Cmd(c) if c == "right" => sym("\\right", Ord),
        Tok::Cmd(_) => sym("\\end", Ord),
        Tok::Ch(c) => ch_node(*c),
        _ => Node::Space(0),
    }
}

fn collect_text(nodes: &[Node], out: &mut String) {
    for n in nodes {
        match n {
            Node::Sym { text, .. } | Node::Text(text, _) => out.push_str(text),
            Node::Row(ns) | Node::Glue(ns) => collect_text(ns, out),
            Node::Scripts { base, .. } => collect_text(std::slice::from_ref(base), out),
            Node::Space(k) => out.push_str(&" ".repeat(*k)),
            _ => {}
        }
    }
}

/// Имя оператора из `\operatorname{…}`: интервалы и известные знаки внутри —
/// как в формуле, остальное как написано.
fn op_text(raw: &str) -> String {
    let mut out = String::new();
    let mut it = raw.chars().peekable();
    while let Some(c) = it.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match it.next() {
            None => break,
            Some(l) if l.is_ascii_alphabetic() => {
                let mut name = String::from(l);
                while it.peek().is_some_and(|c| c.is_ascii_alphabetic()) {
                    name.push(it.next().unwrap());
                }
                match symbol(&name) {
                    Some((t, _, _)) => out.push_str(t),
                    None => {
                        out.push('\\');
                        out.push_str(&name);
                    }
                }
            }
            Some(' ' | ',' | ';' | ':' | '>') => out.push(' '),
            Some('!') => {}
            Some(o) => out.push(o),
        }
    }
    out
}

/// Текст аргумента команды одной строкой.
fn collect_one(n: &Node) -> String {
    let mut out = String::new();
    collect_text(std::slice::from_ref(n), &mut out);
    out
}

fn double_struck(n: Node) -> Node {
    // группа из одного знака — как знак
    let n = match n {
        Node::Row(mut ns) if ns.len() == 1 => ns.pop().unwrap(),
        other => other,
    };
    if let Node::Sym { text, cls, .. } = &n {
        let c = match text.as_str() {
            "A" => '𝔸',
            "B" => '𝔹',
            "C" => 'ℂ',
            "D" => '𝔻',
            "E" => '𝔼',
            "F" => '𝔽',
            "G" => '𝔾',
            "H" => 'ℍ',
            "I" => '𝕀',
            "J" => '𝕁',
            "K" => '𝕂',
            "L" => '𝕃',
            "M" => '𝕄',
            "N" => 'ℕ',
            "O" => '𝕆',
            "P" => 'ℙ',
            "Q" => 'ℚ',
            "R" => 'ℝ',
            "S" => '𝕊',
            "T" => '𝕋',
            "U" => '𝕌',
            "V" => '𝕍',
            "W" => '𝕎',
            "X" => '𝕏',
            "Y" => '𝕐',
            "Z" => 'ℤ',
            "h" => '𝕙',
            "k" => '𝕜',
            d if d.len() == 1 && d.bytes().all(|b| b.is_ascii_digit()) => {
                char::from_u32(0x1D7D8 + (d.as_bytes()[0] - b'0') as u32).unwrap()
            }
            _ => return n,
        };
        return Node::Sym {
            text: c.to_string(),
            cls: *cls,
            lim: false,
        };
    }
    n
}

fn negate(n: Node) -> Node {
    if let Node::Sym { text, cls, lim } = &n {
        let text = match text.as_str() {
            "=" => "≠",
            "∈" => "∉",
            "⊂" => "⊄",
            "⊆" => "⊈",
            "≤" => "≰",
            "≥" => "≱",
            "≡" => "≢",
            "∼" => "≁",
            "≃" => "≄",
            "≈" => "≉",
            "∣" => "∤",
            "∥" => "∦",
            "→" => "↛",
            _ => {
                return Node::Sym {
                    text: format!("{text}\u{338}"),
                    cls: *cls,
                    lim: *lim,
                }
            }
        };
        return Node::Sym {
            text: text.into(),
            cls: *cls,
            lim: *lim,
        };
    }
    n
}

impl Parser {
    fn peek(&self) -> Option<&Tok> {
        self.toks.items.get(self.pos)
    }

    fn next(&mut self) -> Option<Tok> {
        let t = self.toks.items.get(self.pos).cloned();
        self.pos += 1;
        t
    }

    fn is_stop(&self, t: &Tok, stop: Stop) -> bool {
        match (t, stop) {
            (Tok::EBrace, Stop::Brace) => true,
            (Tok::Ch(']'), Stop::Bracket) => true,
            (Tok::Cmd(c), Stop::Right) if c == "right" => true,
            (Tok::Cmd(c), Stop::Env) if c == "end" || c == "right" => true,
            (Tok::Amp | Tok::NewRow, Stop::Env | Stop::EnvBrace) => true,
            (Tok::EBrace, Stop::EnvBrace) => true,
            _ => false,
        }
    }

    fn is_any_stop(&self, t: &Tok) -> bool {
        matches!(t, Tok::EBrace | Tok::Amp | Tok::NewRow | Tok::Ch(']'))
            || matches!(t, Tok::Cmd(c) if c == "right" || c == "end")
    }

    fn eat(&mut self, t: &Tok) -> bool {
        if self.peek() == Some(t) {
            self.pos += 1;
            true
        } else {
            false
        }
    }

    /// Узлы до ограничителя `stop` (сам остаётся в потоке).
    fn list(&mut self, stop: Stop) -> Vec<Node> {
        let mut nodes: Vec<Node> = Vec::new();
        while let Some(t) = self.peek() {
            if self.is_stop(t, stop) {
                break;
            }
            // чужой ограничитель (несбалансированный исходник) — литерал
            if self.is_any_stop(t) {
                let t = t.clone();
                self.pos += 1;
                nodes.push(stop_literal(&t));
                continue;
            }
            // {a \over b}: накопленное — числитель, знаменатель — до
            // ограничителя ТЕКУЩЕЙ группы: `{1 \over x+1}` — дробь 1/(x+1),
            // а `+1` не остаётся снаружи дроби; `{n \choose k+1}` — C(n, k+1)
            if let Tok::Cmd(name) = t {
                if matches!(name.as_str(), "over" | "atop" | "choose") {
                    let binom = name == "choose";
                    self.pos += 1;
                    let den = Node::Row(self.list(stop));
                    let num = Node::Row(std::mem::take(&mut nodes));
                    nodes.push(if binom {
                        Node::Binom(Box::new(num), Box::new(den))
                    } else {
                        Node::Frac(Box::new(num), Box::new(den))
                    });
                    continue;
                }
            }
            let at = self.pos;
            let n = self.atom();
            if !is_empty(&n) {
                // вокруг прямого текста пробелы исходника сохраняются — но
                // пунктуация прилипает к соседу, как в тексте: «0, то»
                let punct = |c: char| ",.;:)?!".contains(c);
                let own = match (&n, nodes.last()) {
                    (Node::Space(_), _) | (_, Some(Node::Space(_))) => false,
                    (Node::Text(t, _), _)
                        if t.starts_with(char::is_whitespace) || t.starts_with(punct) =>
                    {
                        false
                    }
                    (_, Some(Node::Text(t, _)))
                        if t.ends_with(char::is_whitespace) || t.ends_with('(') =>
                    {
                        false
                    }
                    _ => true,
                };
                if self.toks.spaced[at]
                    && own
                    && (matches!(n, Node::Text(..)) || matches!(nodes.last(), Some(Node::Text(..))))
                {
                    nodes.push(Node::Space(1));
                }
                nodes.push(n);
            }
        }
        nodes
    }

    /// Один атом с индексами, штрихами и степенями.
    fn atom(&mut self) -> Node {
        let base = match self.peek().cloned() {
            Some(Tok::Ch(c)) if c.is_ascii_digit() => {
                self.pos += 1;
                let mut text = c.to_string();
                while let Some(Tok::Ch(d)) = self.peek() {
                    if !d.is_ascii_digit() {
                        break;
                    }
                    text.push(*d);
                    self.pos += 1;
                }
                sym(text, Ord)
            }
            // индекс без базы: как в TeX, пустая `{}` под ним
            Some(Tok::Sup | Tok::Sub) => Node::Row(Vec::new()),
            Some(_) => self
                .next()
                .map_or(Node::Row(Vec::new()), |t| self.atom_base(t)),
            None => Node::Row(Vec::new()),
        };
        self.scripts(base)
    }

    fn atom_base(&mut self, t: Tok) -> Node {
        match t {
            Tok::Ch(c) => ch_node(c),
            Tok::Brace => {
                self.depth += 1;
                let ns = if self.depth <= MAX_DEPTH {
                    let ns = self.list(Stop::Brace);
                    self.eat(&Tok::EBrace);
                    ns
                } else {
                    vec![sym("{", Ord)]
                };
                self.depth -= 1;
                Node::Row(ns)
            }
            Tok::Text(t) => Node::Text(t, Ord),
            Tok::OpText(t) => Node::Text(op_text(&t), Op),
            Tok::Cmd(name) => self.command(&name),
            other => stop_literal(&other),
        }
    }

    /// Аргумент: группа или один токен.
    fn arg(&mut self) -> Node {
        match self.next() {
            Some(t) => self.atom_base(t),
            None => Node::Row(Vec::new()),
        }
    }

    /// Атом с индексами. Знаки Unicode для них решаются здесь и один раз:
    /// глифы есть у всего индекса — он выйдет знаками (`xⁿ⁺¹`), хоть у одного
    /// знака нет — записи целиком: `^`/`_` в строке, над и под базой в
    /// раскладке. Индекс не рвётся на «часть глифами, часть латиницей».
    fn scripts_node(
        &self,
        base: Node,
        sup: Option<Box<Node>>,
        sub: Option<Box<Node>>,
        limits: bool,
        sub_first: bool,
    ) -> Node {
        let up = sup
            .as_deref()
            .and_then(|s| unicode_script(s, true, self.scripts));
        let down = sub
            .as_deref()
            .and_then(|s| unicode_script(s, false, self.scripts));
        Node::Scripts {
            base: Box::new(base),
            sup,
            sub,
            limits,
            sub_first,
            up,
            down,
        }
    }

    /// Индексы и штрихи после атома: `x_i^2`, `f''`.
    fn scripts(&mut self, base: Node) -> Node {
        let mut sup = None;
        let mut sub = None;
        let mut sub_first = false;
        let mut primes = 0usize;
        while let Some(t) = self.peek() {
            match t {
                Tok::Sup if sup.is_none() => {
                    self.pos += 1;
                    sup = Some(Box::new(self.arg()));
                }
                Tok::Sub if sub.is_none() => {
                    sub_first = sup.is_none();
                    self.pos += 1;
                    sub = Some(Box::new(self.arg()));
                }
                Tok::Ch('\'') => {
                    while matches!(self.peek(), Some(Tok::Ch('\''))) {
                        primes += 1;
                        self.pos += 1;
                    }
                }
                _ => break,
            }
        }
        let mut node = if sup.is_some() || sub.is_some() {
            let limits = matches!(base, Node::Sym { lim: true, .. } | Node::Line { .. });
            self.scripts_node(base, sup, sub, limits, sub_first)
        } else {
            base
        };
        // ′ и ″; тройной штрих — три одиночных, как в TeX
        let mut marks = String::new();
        if primes == 3 {
            marks.push_str("′′′");
        } else {
            while primes >= 2 {
                marks.push('″');
                primes -= 2;
            }
            if primes == 1 {
                marks.push('′');
            }
        }
        if !marks.is_empty() {
            node = match node {
                Node::Sym { mut text, cls, lim } => {
                    text.push_str(&marks);
                    Node::Sym { text, cls, lim }
                }
                other => Node::Glue(vec![other, sym(marks, Ord)]),
            };
        }
        node
    }

    /// Разделитель после `\left` / `\right`.
    fn delim(&mut self) -> Option<&'static str> {
        match self.next() {
            Some(Tok::Ch(c)) => match c {
                '.' => None,
                '(' => Some("("),
                '[' => Some("["),
                ')' => Some(")"),
                ']' => Some("]"),
                '|' => Some("|"),
                '/' => Some("/"),
                '<' => Some("<"),
                '>' => Some(">"),
                _ => None,
            },
            Some(Tok::Cmd(n)) => match n.as_str() {
                "{" => Some("{"),
                "}" => Some("}"),
                "|" => Some("‖"),
                "langle" => Some("⟨"),
                "rangle" => Some("⟩"),
                "lfloor" => Some("⌊"),
                "rfloor" => Some("⌋"),
                "lceil" => Some("⌈"),
                "rceil" => Some("⌉"),
                "vert" | "lvert" | "rvert" => Some("|"),
                "Vert" | "lVert" | "rVert" => Some("‖"),
                "lbrace" => Some("{"),
                "rbrace" => Some("}"),
                "backslash" => Some("\\"),
                "/" => Some("/"),
                "." => None,
                _ => None,
            },
            _ => None,
        }
    }

    /// `{env}` после `\begin` / `\end`.
    fn env_name(&mut self) -> String {
        if !self.eat(&Tok::Brace) {
            return String::new();
        }
        let ns = self.list(Stop::Brace);
        self.eat(&Tok::EBrace);
        let mut name = String::new();
        collect_text(&ns, &mut name);
        name
    }

    /// Таблица до конца потока или до ограничителя: `&` — клетки, `\\` — строки.
    fn grid(&mut self) -> Grid {
        self.grid_with(Stop::Env)
    }

    fn grid_with(&mut self, stop: Stop) -> Grid {
        let mut rows: Grid = Vec::new();
        let mut row: Vec<Vec<Node>> = Vec::new();
        let mut cell: Vec<Node> = Vec::new();
        loop {
            // вне окружения `\end` и `\right` — чужие: литерал в текущей клетке
            if self.begins == 0
                && matches!(self.peek(), Some(Tok::Cmd(c)) if c == "end" || c == "right")
            {
                self.pos += 1;
                self.stray(&mut cell);
                continue;
            }
            cell.extend(self.list(stop));
            match self.next() {
                Some(Tok::Amp) => {
                    row.push(std::mem::take(&mut cell));
                    continue;
                }
                Some(Tok::NewRow) => {
                    row.push(std::mem::take(&mut cell));
                    rows.push(std::mem::take(&mut row));
                    continue;
                }
                Some(Tok::Cmd(c)) if c == "end" && self.begins > 0 => {
                    self.env_name();
                }
                // `\end` или `\right` без пары: литерал, клетка читается дальше
                Some(Tok::Cmd(c)) if c == "end" || c == "right" => {
                    self.stray(&mut cell);
                    continue;
                }
                _ => {}
            }
            break;
        }
        row.push(cell);
        rows.push(row);
        // висячий `\\` перед концом не даёт пустой строки
        while rows.last().is_some_and(|r| r.iter().all(|c| c.is_empty())) {
            rows.pop();
        }
        rows
    }

    fn command(&mut self, name: &str) -> Node {
        match name {
            "frac" | "dfrac" | "tfrac" | "cfrac" => {
                let a = self.arg();
                let b = self.arg();
                Node::Frac(Box::new(a), Box::new(b))
            }
            "binom" | "dbinom" | "tbinom" => {
                let a = self.arg();
                let b = self.arg();
                Node::Binom(Box::new(a), Box::new(b))
            }
            "sqrt" => {
                let index = if self.eat(&Tok::Ch('[')) {
                    let ns = self.list(Stop::Bracket);
                    self.eat(&Tok::Ch(']'));
                    Some(Box::new(Node::Row(ns)))
                } else {
                    None
                };
                let rad = self.arg();
                let up = index
                    .as_deref()
                    .and_then(|i| unicode_script(i, true, self.scripts));
                Node::Sqrt {
                    index,
                    rad: Box::new(rad),
                    up,
                }
            }
            "left" => {
                let left = self.delim();
                let inner = Node::Row(self.list(Stop::Right));
                let right = if self.eat(&Tok::Cmd("right".into())) {
                    self.delim()
                } else {
                    None
                };
                Node::Delim {
                    left,
                    right,
                    inner: Box::new(inner),
                }
            }
            "begin" => {
                let env_name = self.env_name();
                // спецификация колонок у array и alignat — пропускается
                if matches!(
                    env_name.as_str(),
                    "array" | "alignat" | "alignedat" | "darray" | "dalignat"
                ) && self.eat(&Tok::Brace)
                {
                    let _ = self.list(Stop::Brace);
                    self.eat(&Tok::EBrace);
                }
                self.depth += 1;
                self.begins += 1;
                let rows = if self.depth <= MAX_DEPTH {
                    self.grid_with(Stop::Env)
                } else {
                    Vec::new()
                };
                self.begins -= 1;
                self.depth -= 1;
                Node::Table {
                    env: env_of(&env_name),
                    rows,
                }
            }
            "hat" | "widehat" => self.accent('\u{302}'),
            "overleftarrow" => self.accent('\u{20D6}'),
            "overrightarrow" => self.accent('\u{20D7}'),
            "overleftrightarrow" => self.accent('\u{20E1}'),
            "bar" => self.accent('\u{304}'),
            "vec" => self.accent('\u{20D7}'),
            "tilde" | "widetilde" => self.accent('\u{303}'),
            "dot" => self.accent('\u{307}'),
            "ddot" => self.accent('\u{308}'),
            "acute" => self.accent('\u{301}'),
            "grave" => self.accent('\u{300}'),
            "breve" => self.accent('\u{306}'),
            "check" => self.accent('\u{30C}'),
            "mathring" => self.accent('\u{30A}'),
            "overline" => Node::Line {
                over: true,
                base: Box::new(self.arg()),
            },
            "underline" => Node::Line {
                over: false,
                base: Box::new(self.arg()),
            },
            "mathbb" => double_struck(self.arg()),
            // начертания: в терминале одно — аргумент как математика
            // (mathrm/mathit/mathbf переехали сюда из сырого текста)
            "mathcal" | "mathscr" | "mathfrak" | "bm" | "boldsymbol" | "pmb" | "mathnormal"
            | "mathrm" | "mathit" | "mathbf" => self.arg(),
            "stackrel" | "overset" | "underset" => {
                let first = self.arg();
                let base = self.arg();
                let (sup, sub) = if name == "underset" {
                    (None, Some(Box::new(first)))
                } else {
                    (Some(Box::new(first)), None)
                };
                self.scripts_node(base, sup, sub, true, false)
            }
            "underbrace" | "overbrace" => Node::Line {
                over: name == "overbrace",
                base: Box::new(self.arg()),
            },
            "bmod" => Node::Text(String::from("mod"), Bin),
            "pmod" | "mod" => {
                let m = linear(&self.arg(), false);
                let body = if name == "pmod" {
                    format!("(mod {m})")
                } else {
                    format!("mod {m}")
                };
                Node::Glue(vec![Node::Space(1), sym(body, Ord)])
            }
            "ref" => Node::Text(collect_one(&self.arg()), Ord),
            "eqref" => Node::Text(format!("({})", collect_one(&self.arg())), Ord),
            "not" => negate(self.atom()),
            "substack" => {
                // grid_with(Stop::EnvBrace) потребляет и закрывающую `}`:
                // дополнительный eat съедал ВНЕШНЮЮ скобку индекса, и `^{n}`
                // прилипал к содержимому substack
                let rows = if self.eat(&Tok::Brace) {
                    self.depth += 1;
                    let rows = if self.depth <= MAX_DEPTH {
                        self.grid_with(Stop::EnvBrace)
                    } else {
                        Vec::new()
                    };
                    self.depth -= 1;
                    rows
                } else {
                    Vec::new()
                };
                Node::Table {
                    env: Env::Substack,
                    rows,
                }
            }
            // интервалы: тонкие в клетках терминала — обычный пробел
            "," | ":" | ";" | ">" | " " | "~" | "thinspace" | "medspace" | "thickspace"
            | "enspace" | "nobreakspace" => Node::Space(1),
            "hspace" | "hfill" | "hrulefill" | "dotfill" => {
                if name == "hspace" {
                    self.arg();
                }
                Node::Space(1)
            }
            "vspace" => {
                self.arg();
                Node::Space(0)
            }
            // коробка вокруг и выравнивание в терминале ничего не меняют
            "ensuremath" | "smash" | "vcenter" | "boxed" | "fbox" => self.arg(),
            // ограничители одной командой
            "floor" | "ceil" | "abs" | "norm" => {
                let inner = self.arg();
                let (l, r) = match name {
                    "floor" => ("⌊", "⌋"),
                    "ceil" => ("⌈", "⌉"),
                    "norm" => ("‖", "‖"),
                    _ => ("|", "|"),
                };
                Node::Delim {
                    left: Some(l),
                    right: Some(r),
                    inner: Box::new(inner),
                }
            }
            // команды размера перед ограничителем: сам ограничитель
            "big" | "Big" | "bigg" | "Bigg" | "bigl" | "Bigl" | "biggl" | "Biggl" | "bigr"
            | "Bigr" | "biggr" | "Biggr" | "bigm" | "Bigm" | "biggm" | "Biggm" | "middle" => {
                let cls = match name.chars().last() {
                    Some('l') => Open,
                    Some('r') => Close,
                    _ => Ord,
                };
                let d = self.delim();
                d.map_or(Node::Space(0), |d| sym(d, cls))
            }
            // помеченные стрелки: подпись снизу в [], сверху в {}
            "xleftarrow" | "xrightarrow" => {
                let sub = if self.eat(&Tok::Ch('[')) {
                    let ns = self.list(Stop::Bracket);
                    self.eat(&Tok::Ch(']'));
                    Some(Box::new(Node::Row(ns)))
                } else {
                    None
                };
                let sup = Some(Box::new(self.arg()));
                let base = sym(if name == "xleftarrow" { "←" } else { "→" }, Rel);
                self.scripts_node(base, sup, sub, true, false)
            }
            "newline" => Node::Glue(Vec::new()),
            "!" | "negthinspace" | "negmedspace" | "negthickspace" => Node::Space(0),
            "quad" => Node::Space(2),
            "qquad" => Node::Space(4),
            _ => match symbol(name) {
                Some((text, cls, lim)) => Node::Sym {
                    text: text.to_string(),
                    cls,
                    lim,
                },
                None => {
                    // \% \& \# \_ — сам символ; неизвестная команда — как написана,
                    // вместе с аргументом в скобках, если он есть
                    if name.chars().all(|c| !c.is_ascii_alphabetic()) {
                        return sym(name, Ord);
                    }
                    let mut raw = format!("\\{name}");
                    raw.push_str(&self.raw_args());
                    Node::Text(raw, Ord)
                }
            },
        }
    }

    /// Висячий `\end{…}` или `\right` вне окружения — литерал как написан.
    /// Токен команды уже снят, `self.pos` — за ним.
    fn stray(&mut self, cell: &mut Vec<Node>) {
        let k = self.pos - 1;
        if self.toks.items[k] == Tok::Cmd(String::from("end")) {
            self.env_name();
        }
        let end = self.toks.to[self.pos - 1];
        let from = self.toks.from[k];
        cell.push(sym(
            self.src
                .chars()
                .skip(from)
                .take(end - from)
                .collect::<String>(),
            Ord,
        ));
        self.spaced(cell);
    }

    /// Пробел перед следующим токеном остаётся: у литерала из сломанного
    /// исходника соседи не должны приклеиваться.
    fn spaced(&mut self, cell: &mut Vec<Node>) {
        if self.toks.spaced.get(self.pos).copied().unwrap_or(false) {
            cell.push(Node::Space(1));
        }
    }

    /// Аргументы неизвестной команды как написаны: `{…}` и `[…]` подряд.
    fn raw_args(&mut self) -> String {
        let mut out = String::new();
        loop {
            let close = match self.peek() {
                Some(Tok::Brace) => Tok::EBrace,
                Some(Tok::Ch('[')) => Tok::Ch(']'),
                _ => return out,
            };
            let open = self.pos;
            let mut depth = 0usize;
            let end = self.toks.items[open..]
                .iter()
                .position(|t| {
                    match t {
                        Tok::Brace if close == Tok::EBrace => depth += 1,
                        Tok::EBrace if close == Tok::EBrace => depth -= 1,
                        _ => {}
                    }
                    *t == close && depth == 0
                })
                .map(|k| open + k);
            match end {
                Some(e) => {
                    let (a, b) = (self.toks.from[open], self.toks.to[e]);
                    out.push_str(&self.src.chars().skip(a).take(b - a).collect::<String>());
                    self.pos = e + 1;
                }
                // без пары скобка остаётся потоку
                None => return out,
            }
        }
    }

    fn accent(&mut self, mark: char) -> Node {
        let base = self.arg();
        Node::Accent(mark, Box::new(base))
    }
}

/* ===== Символы ===== */

const O: (Class, bool) = (Ord, false);
const B: (Class, bool) = (Bin, false);
const R: (Class, bool) = (Rel, false);
const P: (Class, bool) = (Punct, false);
const F: (Class, bool) = (Op, false);
/// оператор с пределами
const L: (Class, bool) = (Op, true);
const OP: (Class, bool) = (Open, false);
const CL: (Class, bool) = (Close, false);

/// (текст, класс, пределы) по имени команды без обратного слеша.
fn symbol(name: &str) -> Option<(&'static str, Class, bool)> {
    let (text, (cls, lim)) = match name {
        // греческие строчные
        "alpha" => ("α", O),
        "beta" => ("β", O),
        "gamma" => ("γ", O),
        "delta" => ("δ", O),
        "epsilon" => ("ϵ", O),
        "varepsilon" => ("ε", O),
        "zeta" => ("ζ", O),
        "eta" => ("η", O),
        "theta" => ("θ", O),
        "vartheta" => ("ϑ", O),
        "iota" => ("ι", O),
        "kappa" => ("κ", O),
        "varkappa" => ("ϰ", O),
        "lambda" => ("λ", O),
        "mu" => ("μ", O),
        "nu" => ("ν", O),
        "xi" => ("ξ", O),
        "pi" => ("π", O),
        "varpi" => ("ϖ", O),
        "rho" => ("ρ", O),
        "varrho" => ("ϱ", O),
        "sigma" => ("σ", O),
        "varsigma" => ("ς", O),
        "tau" => ("τ", O),
        "upsilon" => ("υ", O),
        "phi" => ("ϕ", O),
        "varphi" => ("φ", O),
        "chi" => ("χ", O),
        "psi" => ("ψ", O),
        "omega" => ("ω", O),
        "digamma" => ("ϝ", O),
        // заглавные
        "Gamma" => ("Γ", O),
        "Delta" => ("Δ", O),
        "Theta" => ("Θ", O),
        "Lambda" => ("Λ", O),
        "Xi" => ("Ξ", O),
        "Pi" => ("Π", O),
        "Sigma" => ("Σ", O),
        "Upsilon" => ("Υ", O),
        "Phi" => ("Φ", O),
        "Psi" => ("Ψ", O),
        "Omega" => ("Ω", O),
        // большие операторы: с пределами
        "sum" => ("∑", L),
        "prod" => ("∏", L),
        "coprod" => ("∐", L),
        "bigcup" => ("⋃", L),
        "bigcap" => ("⋂", L),
        "bigoplus" => ("⨁", L),
        "bigotimes" => ("⨂", L),
        "bigodot" => ("⨀", L),
        "biguplus" => ("⨄", L),
        "bigsqcup" => ("⨆", L),
        "bigvee" => ("⋁", L),
        "bigwedge" => ("⋀", L),
        // … и без
        "int" | "smallint" => ("∫", F),
        "intop" => ("∫", L),
        "iint" => ("∬", F),
        "iiint" => ("∭", F),
        "oint" => ("∮", F),
        "oiint" => ("∯", F),
        "oiiint" => ("∰", F),
        // функции
        "sin" => ("sin", F),
        "cos" => ("cos", F),
        "tan" => ("tan", F),
        "cot" => ("cot", F),
        "sec" => ("sec", F),
        "csc" => ("csc", F),
        "arcsin" => ("arcsin", F),
        "arccos" => ("arccos", F),
        "arctan" => ("arctan", F),
        "sinh" => ("sinh", F),
        "cosh" => ("cosh", F),
        "tanh" => ("tanh", F),
        "coth" => ("coth", F),
        "log" => ("log", F),
        "ln" => ("ln", F),
        "lg" => ("lg", F),
        "exp" => ("exp", F),
        "det" => ("det", L),
        "sgn" => ("sgn", F),
        "dim" => ("dim", F),
        "ker" => ("ker", F),
        "deg" => ("deg", F),
        "gcd" => ("gcd", L),
        "lcm" => ("lcm", F),
        "hom" => ("hom", F),
        "arg" => ("arg", F),
        "Pr" => ("Pr", L),
        "lim" => ("lim", L),
        "limsup" => ("lim sup", L),
        "liminf" => ("lim inf", L),
        "max" => ("max", L),
        "min" => ("min", L),
        "sup" => ("sup", L),
        "inf" => ("inf", L),
        "argmax" => ("arg max", L),
        "argmin" => ("arg min", L),
        // бинарные операции
        "pm" => ("±", B),
        "mp" => ("∓", B),
        "times" => ("×", B),
        "div" => ("÷", B),
        "ast" => ("∗", B),
        "star" => ("⋆", B),
        "circ" => ("∘", B),
        "bullet" => ("•", B),
        "cdot" => ("·", B),
        "cap" => ("∩", B),
        "cup" => ("∪", B),
        "uplus" => ("⊎", B),
        "sqcap" => ("⊓", B),
        "sqcup" => ("⊔", B),
        "vee" | "lor" => ("∨", B),
        "wedge" | "land" => ("∧", B),
        "setminus" | "smallsetminus" => ("∖", B),
        "wr" => ("≀", B),
        "diamond" => ("⋄", B),
        "bigtriangleup" | "varbigtriangleup" => ("△", B),
        "bigtriangledown" | "varbigtriangledown" => ("▽", B),
        "triangleleft" => ("◃", B),
        "triangleright" => ("▹", B),
        "lhd" => ("⊲", B),
        "rhd" => ("⊳", B),
        "vartriangleleft" => ("⊲", B),
        "vartriangleright" => ("⊳", B),
        "boxplus" => ("⊞", B),
        "boxminus" => ("⊟", B),
        "boxtimes" => ("⊠", B),
        "boxdot" => ("⊡", B),
        "circledast" => ("⊛", B),
        "circledcirc" => ("⊚", B),
        "oplus" => ("⊕", B),
        "ominus" => ("⊖", B),
        "otimes" => ("⊗", B),
        "oslash" => ("⊘", B),
        "odot" => ("⊙", B),
        "bigcirc" => ("○", B),
        "dagger" => ("†", B),
        "ddagger" => ("‡", B),
        "amalg" => ("⨿", B),
        "*" => ("∗", B),
        // отношения
        "owns" => ("∋", R),
        "sqsubset" => ("⊏", R),
        "sqsupset" => ("⊐", R),
        "Doteq" => ("≒", R),
        "Leadsto" | "leadsto" => ("⇝", R),
        "longleftrightarrow" => ("⟷", R),
        "nleftrightarrow" => ("↮", R),
        "rightsquigarrow" => ("↝", R),
        "leftrightsquigarrow" => ("↭", R),
        "twoheadrightarrow" => ("↠", R),
        "dashrightarrow" => ("⇢", R),
        "dashleftarrow" => ("⇠", R),
        "multimap" => ("⊸", R),
        "upharpoonright" | "restriction" => ("↾", R),
        "upharpoonleft" => ("↿", R),
        "downharpoonright" => ("⇂", R),
        "downharpoonleft" => ("⇃", R),
        "vartrianglelefteq" | "unlhd" => ("⊴", R),
        "vartrianglerighteq" | "unrhd" => ("⊵", R),
        "leq" | "le" | "leqslant" => ("≤", R),
        "geq" | "ge" | "geqslant" => ("≥", R),
        "neq" | "ne" => ("≠", R),
        "equiv" => ("≡", R),
        "sim" => ("∼", R),
        "simeq" => ("≃", R),
        "approx" => ("≈", R),
        "cong" => ("≅", R),
        "propto" => ("∝", R),
        "ll" => ("≪", R),
        "gg" => ("≫", R),
        "subset" => ("⊂", R),
        "supset" => ("⊃", R),
        "subseteq" => ("⊆", R),
        "supseteq" => ("⊇", R),
        "subsetneq" => ("⊊", R),
        "supsetneq" => ("⊋", R),
        "in" => ("∈", R),
        "ni" => ("∋", R),
        "notin" => ("∉", R),
        "prec" => ("≺", R),
        "succ" => ("≻", R),
        "preceq" => ("⪯", R),
        "succeq" => ("⪰", R),
        "parallel" => ("∥", R),
        "perp" | "bot" => ("⊥", R),
        "mid" => ("∣", R),
        "nmid" => ("∤", R),
        "models" | "vDash" => ("⊨", R),
        "vdash" => ("⊢", R),
        "dashv" => ("⊣", R),
        "asymp" => ("≍", R),
        "doteq" => ("≐", R),
        "triangleq" => ("≜", R),
        "leqq" => ("≦", R),
        "geqq" => ("≧", R),
        "lneqq" | "lneq" => ("≨", R),
        "gneqq" | "gneq" => ("≩", R),
        "nless" => ("≮", R),
        "ngtr" => ("≯", R),
        "nleq" => ("≰", R),
        "ngeq" => ("≱", R),
        "nsubseteq" => ("⊈", R),
        "nsupseteq" => ("⊉", R),
        "sqsubseteq" => ("⊑", R),
        "sqsupseteq" => ("⊒", R),
        "smile" => ("⌣", R),
        "frown" => ("⌢", R),
        "bowtie" | "Join" => ("⋈", R),
        "lesssim" => ("≲", R),
        "gtrsim" => ("≳", R),
        "lesseqgtr" => ("≶", R),
        "gtreqless" => ("≷", R),
        "therefore" => ("∴", R),
        "because" => ("∵", R),
        "varpropto" => ("∝", R),
        // стрелки
        "to" | "rightarrow" | "longrightarrow" => ("→", R),
        "gets" | "leftarrow" | "longleftarrow" => ("←", R),
        "mapsto" => ("↦", R),
        "longmapsto" => ("⟼", R),
        "hookrightarrow" => ("↪", R),
        "hookleftarrow" => ("↩", R),
        "leftrightarrow" => ("↔", R),
        "Leftrightarrow" | "Longleftrightarrow" | "iff" => ("⇔", R),
        "Rightarrow" | "Longrightarrow" | "implies" => ("⇒", R),
        "Leftarrow" | "Longleftarrow" | "impliedby" => ("⇐", R),
        "uparrow" => ("↑", R),
        "downarrow" => ("↓", R),
        "updownarrow" => ("↕", R),
        "Uparrow" => ("⇑", R),
        "Downarrow" => ("⇓", R),
        "Updownarrow" => ("⇕", R),
        "nearrow" => ("↗", R),
        "searrow" => ("↘", R),
        "swarrow" => ("↙", R),
        "nwarrow" => ("↖", R),
        "rightharpoonup" => ("⇀", R),
        "rightharpoondown" => ("⇁", R),
        "leftharpoonup" => ("↼", R),
        "leftharpoondown" => ("↽", R),
        "rightleftharpoons" => ("⇌", R),
        // прочие символы
        "surd" => ("√", O),
        "infty" => ("∞", O),
        "partial" => ("∂", O),
        "nabla" => ("∇", O),
        "hbar" => ("ℏ", O),
        "imath" => ("ı", O),
        "jmath" => ("ȷ", O),
        "ell" => ("ℓ", O),
        "Re" => ("ℜ", O),
        "Im" => ("ℑ", O),
        "aleph" => ("ℵ", O),
        "beth" => ("ℶ", O),
        "gimel" => ("ℷ", O),
        "daleth" => ("ℸ", O),
        "wp" => ("℘", O),
        "prime" => ("′", O),
        "dprime" => ("″", O),
        "tprime" => ("‴", O),
        "backprime" => ("‵", O),
        "backdprime" => ("‶", O),
        "backtrprime" => ("‷", O),
        "emptyset" | "varnothing" | "revemptyset" | "vanothing" => ("∅", O),
        "circledR" => ("®", O),
        "forall" => ("∀", O),
        "exists" => ("∃", O),
        "nexists" => ("∄", O),
        "neg" | "lnot" => ("¬", O),
        "top" => ("⊤", O),
        "angle" => ("∠", O),
        "measuredangle" => ("∡", O),
        "triangle" => ("△", O),
        "square" | "Box" => ("□", O),
        "blacksquare" => ("■", O),
        "blacktriangle" => ("▲", O),
        "blacktriangledown" => ("▼", O),
        "lozenge" => ("◊", O),
        "Diamond" => ("◇", O),
        "diamondsuit" => ("♢", O),
        "clubsuit" => ("♣", O),
        "heartsuit" => ("♥", O),
        "spadesuit" => ("♠", O),
        "flat" => ("♭", O),
        "natural" => ("♮", O),
        "sharp" => ("♯", O),
        "S" => ("§", O),
        "P" => ("¶", O),
        "copyright" => ("©", O),
        "pounds" => ("£", O),
        "euro" => ("€", O),
        "yen" => ("¥", O),
        "checkmark" => ("✓", O),
        "backslash" | "textbackslash" => ("\\", O),
        "mathdollar" => ("$", O),
        "mathsection" => ("§", O),
        "mathparagraph" => ("¶", O),
        "mathsterling" => ("£", O),
        "mathunderscore" => ("_", O),
        "degree" => ("°", O),
        "complement" => ("∁", O),
        "mho" => ("℧", O),
        "cdots" | "dotsb" | "dotsm" | "dotsi" => ("⋯", O),
        "ldots" | "dots" | "dotsc" | "dotso" => ("…", O),
        "vdots" => ("⋮", O),
        "ddots" => ("⋱", O),
        "iddots" => ("⋰", O),
        // ограничители
        "langle" => ("⟨", OP),
        "rangle" => ("⟩", CL),
        "lceil" => ("⌈", OP),
        "rceil" => ("⌉", CL),
        "lfloor" => ("⌊", OP),
        "rfloor" => ("⌋", CL),
        "{" => ("{", OP),
        "}" => ("}", CL),
        "|" => ("‖", O),
        "vert" => ("|", O),
        "Vert" => ("‖", O),
        "lbrace" => ("{", OP),
        "rbrace" => ("}", CL),
        "lbrack" => ("[", OP),
        "rbrack" => ("]", CL),
        "colon" => (":", P),
        _ => return None,
    };
    Some((text, cls, lim))
}

/* ===== Раскладка: коробка строк с базовой линией ===== */

struct Bx {
    lines: Vec<String>,
    /// номер строки на базовой линии
    base: usize,
}

impl Bx {
    fn one(s: impl Into<String>) -> Bx {
        Bx {
            lines: vec![s.into()],
            base: 0,
        }
    }

    fn w(&self) -> usize {
        self.lines.iter().map(|l| str_width(l)).max().unwrap_or(0)
    }

    fn asc(&self) -> usize {
        self.base
    }

    fn desc(&self) -> usize {
        self.lines.len() - 1 - self.base
    }

    /// ровно один видимый знак в одной строке
    fn single_cell(&self) -> bool {
        self.lines.len() == 1 && self.w() == 1
    }
}

/// Коробку ставят колонкой `col`, базовой строкой в `base_row`; `at` —
/// текущая колонка каждой строки. Без него ширину строки мерили бы заново
/// на каждую коробку — квадрат: формула из 32 000 атомов рисовалась 5 секунд.
fn place(lines: &mut [String], at: &mut [usize], part: &Bx, col: usize, base_row: usize) {
    for (k, line) in part.lines.iter().enumerate() {
        let r = base_row + k - part.base;
        if at[r] < col {
            lines[r].push_str(&" ".repeat(col - at[r]));
            at[r] = col;
        }
        lines[r].push_str(line);
        at[r] += str_width(line);
    }
}

/// Склейка: часть — (коробка, колонка, сдвиг базовой линии вниз). Базовая
/// линия результата — нулевой сдвиг.
fn compose(parts: Vec<(Bx, usize, isize)>) -> Bx {
    let top = parts
        .iter()
        .map(|(b, _, dy)| dy - b.asc() as isize)
        .min()
        .unwrap_or(0);
    let bottom = parts
        .iter()
        .map(|(b, _, dy)| dy + b.desc() as isize)
        .max()
        .unwrap_or(0);
    let mut lines = vec![String::new(); (bottom - top + 1).max(1) as usize];
    let mut at = vec![0usize; lines.len()];
    for (b, col, dy) in &parts {
        place(&mut lines, &mut at, b, *col, (*dy - top) as usize);
    }
    Bx {
        lines,
        base: (-top) as usize,
    }
}

/// Коробки в ряд по базовой линии, вплотную.
fn hcat(boxes: impl IntoIterator<Item = Bx>) -> Bx {
    let mut parts = Vec::new();
    let mut col = 0usize;
    for b in boxes {
        let w = b.w();
        parts.push((b, col, 0));
        col += w;
    }
    compose(parts)
}

fn layout(n: &Node) -> Bx {
    match n {
        Node::Sym { text, .. } | Node::Text(text, _) => Bx::one(text.clone()),
        Node::Space(k) => Bx::one(" ".repeat(*k)),
        Node::Row(ns) => row_box(ns),
        Node::Glue(ns) => hcat(ns.iter().map(layout)),
        Node::Scripts {
            base,
            sup,
            sub,
            limits,
            sub_first,
            up,
            down,
        } => scripts_box(
            base,
            sup.as_deref(),
            sub.as_deref(),
            *limits,
            *sub_first,
            up.as_deref(),
            down.as_deref(),
        ),
        Node::Frac(a, b) => frac_box(a, b, true),
        Node::Binom(a, b) => surround(frac_box(a, b, false), Some("("), Some(")")),
        Node::Sqrt { index, rad, up } => sqrt_box(index.as_deref(), up.as_deref(), rad),
        Node::Delim { left, right, inner } => surround(layout(inner), *left, *right),
        Node::Table { env, rows } => table_box(*env, rows),
        Node::Accent(mark, base) => accent_box(*mark, base),
        Node::Line { over, base } => line_box(*over, base),
    }
}

fn row_box(nodes: &[Node]) -> Bx {
    let mut boxes = Vec::new();
    for (n, gap) in spaced(nodes) {
        if gap > 0 {
            boxes.push(Bx::one(" ".repeat(gap)));
        }
        boxes.push(layout(n));
    }
    hcat(boxes)
}

/// Узлы с интервалами по классам атомов: кто за кем стоит.
fn spaced(nodes: &[Node]) -> Vec<(&Node, usize)> {
    let mut out = Vec::new();
    // класс предыдущего атома; None — начало ряда
    let mut prev: Option<Class> = None;
    // только что был явный интервал: автоматический не нужен
    let mut explicit = false;
    // предыдущим стояла дробь или бином: в клетках они читаются как произведение
    let mut was_airy = false;
    for n in nodes {
        if let Node::Space(_) = n {
            out.push((n, 0));
            explicit = true;
            continue;
        }
        let mut cls = class(n);
        // унарный знак: в начале ряда, после скобки, знака или отношения
        if cls == Bin && matches!(prev, None | Some(Open | Punct | Rel | Bin)) {
            cls = Ord;
        }
        let airy = matches!(n, Node::Frac(..) | Node::Binom(..));
        let gap = if explicit {
            0
        } else {
            // дробь и бином — с интервалом от соседа, но не от края
            prev.map_or(0, |p| gap_of(p, cls).max(usize::from(airy || was_airy)))
        };
        out.push((n, gap));
        prev = Some(cls);
        explicit = false;
        was_airy = airy;
    }
    out
}

fn gap_of(prev: Class, cur: Class) -> usize {
    match cur {
        Bin => 1,
        // x = = y: отношение за отношением — вплотную (после пунктуации, как в
        // TeX, остаётся тонкий интервал: a\colon=b → a: = b)
        Rel if prev == Rel => 0,
        Rel => 1,
        Punct => 0,
        _ => match prev {
            Bin | Rel | Punct => 1,
            // 2 sin x, x log y — тонкий интервал перед оператором
            Op if matches!(cur, Ord | Op) => 1,
            Ord | Close if cur == Op => 1,
            _ => 0,
        },
    }
}

fn scripts_box(
    base: &Node,
    sup: Option<&Node>,
    sub: Option<&Node>,
    limits: bool,
    sub_first: bool,
    up: Option<&str>,
    down: Option<&str>,
) -> Bx {
    let b = layout(base);
    if limits && (sup.is_some() || sub.is_some()) {
        // пределы сверху и снизу, по центру базы
        let s = sup.map(layout);
        let t = sub.map(layout);
        let (wb, basc, bdesc) = (b.w(), b.asc(), b.desc());
        let w = wb
            .max(s.as_ref().map_or(0, Bx::w))
            .max(t.as_ref().map_or(0, Bx::w));
        let mut parts = vec![(b, (w - wb) / 2, 0)];
        if let Some(s) = s {
            let ws = s.w();
            let dy = -(basc as isize + 1 + s.desc() as isize);
            parts.push((s, (w - ws) / 2, dy));
        }
        if let Some(t) = t {
            let wt = t.w();
            let dy = bdesc as isize + 1 + t.asc() as isize;
            parts.push((t, (w - wt) / 2, dy));
        }
        return compose(parts);
    }
    // глифы есть у каждого из стоящих индексов — иначе оба встают над и под базу
    let mapped = sup.is_none() == up.is_none() && sub.is_none() == down.is_none();
    let bw = b.w();
    let mut parts = vec![(b, 0, 0)];
    if mapped {
        // Unicode-знаки: в той же строке, в порядке исходника
        let pair = if sub_first { [down, up] } else { [up, down] };
        let mut col = bw;
        for u in pair.into_iter().flatten() {
            parts.push((Bx::one(u), col, 0));
            col += str_width(u);
        }
    } else {
        // над и под базой — в одной колонке, с отступом в пробел; нижняя
        // выносная строка степени не должна задевать индекс
        let col = bw + 1;
        let mut sub_dy = 1usize;
        if let Some(s) = sup {
            let sb = layout(s);
            sub_dy = sb.desc();
            parts.push((sb, col, -1));
        }
        if let Some(t) = sub {
            let tb = layout(t);
            let dy = (sub_dy + tb.asc()).max(1);
            parts.push((tb, col, dy as isize));
        }
    }
    compose(parts)
}

fn frac_box(num: &Node, den: &Node, rule: bool) -> Bx {
    let n = layout(num);
    let d = layout(den);
    let (wn, wd) = (n.w(), d.w());
    let (dn, ad) = (n.desc(), d.asc());
    let w = wn.max(wd) + 2;
    compose(vec![
        (n, (w - wn) / 2, -(dn as isize + 1)),
        (
            Bx::one(if rule { "─".repeat(w) } else { " ".repeat(w) }),
            0,
            0,
        ),
        (d, (w - wd) / 2, ad as isize + 1),
    ])
}

/// Растянутые ограничители вокруг коробки.
fn surround(inner: Bx, left: Option<&str>, right: Option<&str>) -> Bx {
    let (h, iw) = (inner.lines.len(), inner.w());
    let l = left.map(|d| delim_col(d, h, inner.base));
    let r = right.map(|d| delim_col(d, h, inner.base));
    let lw = l.as_ref().map_or(0, Bx::w);
    compose(vec![
        (l.unwrap_or_else(|| Bx::one("")), 0, 0),
        (inner, lw, 0),
        (r.unwrap_or_else(|| Bx::one("")), lw + iw, 0),
    ])
}

/// Колонка ограничителя высотой `h` строк с базовой строкой `base`.
fn delim_col(d: &str, h: usize, base: usize) -> Bx {
    if h <= 1 {
        return Bx::one(d);
    }
    match tall_delim(d) {
        Some((top, mid, bot)) => Bx {
            lines: (0..h)
                .map(|r| {
                    match r {
                        0 => top,
                        x if x == h - 1 => bot,
                        _ => mid,
                    }
                    .to_string()
                })
                .collect(),
            base,
        },
        // расти нечему: знак только на базовой строке
        None => Bx {
            lines: (0..h)
                .map(|r| {
                    if r == base {
                        d.to_string()
                    } else {
                        String::new()
                    }
                })
                .collect(),
            base,
        },
    }
}

/// Верх, середина и низ растянутого ограничителя.
fn tall_delim(d: &str) -> Option<(char, char, char)> {
    Some(match d {
        "(" => ('⎛', '⎜', '⎝'),
        ")" => ('⎞', '⎟', '⎠'),
        "[" => ('⎡', '⎢', '⎣'),
        "]" => ('⎤', '⎥', '⎦'),
        "{" => ('⎧', '⎨', '⎩'),
        "}" => ('⎫', '⎬', '⎭'),
        "⌊" => ('⎢', '⎢', '⎣'),
        "⌋" => ('⎥', '⎥', '⎦'),
        "⌈" => ('⎡', '⎢', '⎢'),
        "⌉" => ('⎤', '⎥', '⎥'),
        "|" => ('│', '│', '│'),
        "‖" => ('‖', '‖', '‖'),
        _ => return None,
    })
}

fn sqrt_box(index: Option<&Node>, up: Option<&str>, rad: &Node) -> Bx {
    let r = layout(rad);
    let idx = index.map(|i| (linear(i, true), up));
    if r.single_cell() {
        // короткая запись для одного знака: √2, ∛x, ⁵√x, √[5]x — как в строке
        return hcat(vec![
            Bx::one(match idx.as_ref() {
                None => "√".to_string(),
                Some((i, _)) if i == "3" => "∛".to_string(),
                Some((i, _)) if i == "4" => "∜".to_string(),
                Some((_, Some(u))) => format!("{u}√"),
                Some((i, None)) => format!("√[{i}]"),
            }),
            r,
        ]);
    }
    let h = r.asc() + 1;
    // выражение в одну строку: черта начинается над первым его знаком, крючок
    // подводит к ней; выше — наклонная в h ступеней (клетка перед чертой — `╱`)
    let (free, col) = if h == 1 { (2, 2) } else { (h + 1, h + 2) };
    let mut lines = vec![String::new(); h + r.desc() + 1];
    lines[0] = format!(
        "{}{}{}",
        " ".repeat(free),
        if h == 1 { "" } else { "╱" },
        "─".repeat(r.w())
    );
    for (j, line) in lines.iter_mut().enumerate().take(h).skip(1) {
        *line = format!("{}╱", " ".repeat(h + 1 - j));
    }
    lines[h] = "╲╱".to_string();
    // строки уже начаты крючком и наклонной: колонки — от их ширины
    let mut at: Vec<usize> = lines.iter().map(|l| str_width(l)).collect();
    place(&mut lines, &mut at, &r, col, h);
    // показатель корня — в левом верхнем углу, если там помещается
    if let Some((i, _)) = idx.as_ref() {
        let text = match up {
            Some(u) => u.to_string(),
            // ∛ и ∜ — не степенные знаки: остаются и в режиме `Ascii`
            None if i == "3" => "∛".to_string(),
            None if i == "4" => "∜".to_string(),
            None => format!("[{i}]"),
        };
        if str_width(&text) <= free {
            // свободные клетки перед чертой отходят показателю
            let head: String = lines[0].chars().skip(free).collect();
            lines[0] = format!("{}{text}{head}", " ".repeat(free - str_width(&text)));
        } else {
            let iw = str_width(&text);
            return compose(vec![
                (Bx::one(text), 0, 0),
                (Bx { lines, base: h }, iw, h as isize),
            ]);
        }
    }
    Bx { lines, base: h }
}

fn accent_box(mark: char, base: &Node) -> Bx {
    let mut b = layout(base);
    if b.w() == 0 {
        return b;
    }
    if b.single_cell() {
        b.lines[0].push(mark);
        return b;
    }
    // знак над серединой — отдельной строкой
    let sign = match mark {
        '\u{302}' => '^',
        '\u{303}' => '~',
        '\u{304}' => '¯',
        '\u{307}' => '˙',
        '\u{308}' => '¨',
        '\u{20D6}' => '←',
        '\u{20D7}' => '→',
        '\u{20E1}' => '↔',
        _ => '^',
    };
    let (w, asc) = (b.w(), b.asc());
    compose(vec![
        (b, 0, 0),
        (Bx::one(sign), w.saturating_sub(1) / 2, -(asc as isize + 1)),
    ])
}

fn line_box(over: bool, base: &Node) -> Bx {
    let b = layout(base);
    if b.w() == 0 {
        return b;
    }
    let rule = Bx::one("─".repeat(b.w()));
    let dy = if over {
        -(b.asc() as isize + 1)
    } else {
        b.desc() as isize + 1
    };
    compose(vec![(b, 0, 0), (rule, 0, dy)])
}

/// Матрицы и выравниваемые окружения: строки таблицы друг под другом,
/// базовая линия результата — в средней строке.
fn table_box(env: Env, rows: &[Vec<Vec<Node>>]) -> Bx {
    let laid: Vec<Vec<Bx>> = rows
        .iter()
        .map(|r| r.iter().map(|c| row_box(c)).collect())
        .collect();
    let cols = laid.iter().map(Vec::len).max().unwrap_or(0);
    let gap = match env {
        Env::Substack => 1,
        Env::Cases => 3,
        _ => 2,
    };
    let col_w: Vec<usize> = (0..cols)
        .map(|c| {
            laid.iter()
                .filter_map(|r| r.get(c))
                .map(Bx::w)
                .max()
                .unwrap_or(0)
        })
        .collect();
    let total = col_w.iter().sum::<usize>() + gap * cols.saturating_sub(1);
    let asc: Vec<usize> = laid
        .iter()
        .map(|r| r.iter().map(Bx::asc).max().unwrap_or(0))
        .collect();
    let top: Vec<usize> = laid
        .iter()
        .scan(0usize, |acc, r| {
            let t = *acc;
            *acc += r.iter().map(|b| b.lines.len()).max().unwrap_or(1);
            Some(t)
        })
        .collect();
    let mid = rows.len().saturating_sub(1) / 2;
    let base_row = top.get(mid).copied().unwrap_or(0) + asc.get(mid).copied().unwrap_or(0);
    let centered = matches!(
        env,
        Env::Matrix | Env::Paren | Env::Bracket | Env::Brace | Env::Vert | Env::VertVert
    ) || env == Env::EqnArray;
    let mut parts = Vec::new();
    for (ri, row) in laid.into_iter().enumerate() {
        let dy = (top[ri] + asc[ri]) as isize - base_row as isize;
        // строки gather — по центру самой широкой
        let row_w = row.iter().map(Bx::w).sum::<usize>() + gap * row.len().saturating_sub(1);
        let mut x = if matches!(env, Env::Gather | Env::Substack) {
            (total - row_w) / 2
        } else {
            0
        };
        for (c, b) in row.into_iter().enumerate() {
            let w = b.w();
            // align: нечётные колонки прижаты вправо, чётные — влево
            let right = match env {
                Env::Align => c % 2 == 0,
                Env::EqnArray => c == 0,
                _ => false,
            };
            let off = if right {
                col_w[c] - w
            } else if centered && !(env == Env::EqnArray && c == 2) {
                (col_w[c] - w) / 2
            } else {
                0
            };
            parts.push((b, x + off, dy));
            x += col_w[c] + gap;
        }
    }
    let t = compose(parts);
    let (l, r) = env_delims(env);
    surround(t, l, r)
}

fn grid_box(rows: &Grid) -> Bx {
    match rows.as_slice() {
        [cell] if cell.len() == 1 => row_box(&cell[0]),
        _ if rows.iter().all(|r| r.len() == 1) => table_box(Env::Gather, rows),
        _ => table_box(Env::Align, rows),
    }
}

/* ===== Одна строка ===== */

fn linear_grid(rows: &Grid) -> String {
    match rows.as_slice() {
        [cell] if cell.len() == 1 => linear_row(&cell[0], false),
        _ => rows
            .iter()
            .map(|r| {
                r.iter()
                    .map(|c| linear_row(c, false))
                    .collect::<Vec<_>>()
                    .join(" ")
            })
            .collect::<Vec<_>>()
            .join("; "),
    }
}

/// `tight` — без автоматических интервалов (индекс целиком в Unicode-знаки).
fn linear_row(nodes: &[Node], tight: bool) -> String {
    let mut out = String::new();
    for (n, gap) in spaced(nodes) {
        if !tight && gap > 0 {
            out.push_str(&" ".repeat(gap));
        }
        out.push_str(&linear(n, tight));
    }
    out
}

fn linear(n: &Node, tight: bool) -> String {
    match n {
        Node::Sym { text, .. } | Node::Text(text, _) => text.clone(),
        Node::Space(k) => " ".repeat(*k),
        Node::Row(ns) => linear_row(ns, tight),
        Node::Glue(ns) => linear_row(ns, true),
        Node::Scripts {
            base,
            sup,
            sub,
            sub_first,
            up,
            down,
            ..
        } => {
            let mut s = linear(base, tight);
            let mut put = |x: Option<&Node>, g: Option<&str>, is_sup: bool| {
                if let Some(x) = x {
                    s.push_str(&script_text(x, g, is_sup));
                }
            };
            if *sub_first {
                put(sub.as_deref(), down.as_deref(), false);
                put(sup.as_deref(), up.as_deref(), true);
            } else {
                put(sup.as_deref(), up.as_deref(), true);
                put(sub.as_deref(), down.as_deref(), false);
            }
            s
        }
        Node::Frac(a, b) => format!("{}/{}", factor_text(a, false), factor_text(b, true)),
        Node::Binom(a, b) => format!("C({}, {})", linear(a, false), linear(b, false)),
        Node::Sqrt { index, rad, up } => sqrt_text(index.as_deref(), up.as_deref(), rad),
        Node::Delim { left, right, inner } => format!(
            "{}{}{}",
            left.unwrap_or(""),
            linear(inner, tight),
            right.unwrap_or("")
        ),
        Node::Table { env, rows } => table_text(*env, rows),
        Node::Accent(mark, base) => format!("{}{mark}", linear(base, tight)),
        // линия над (под) каждым знаком: одна на всё выражение в строке не рисуется
        Node::Line { over, base } => {
            let mark = if *over { '\u{305}' } else { '\u{332}' };
            let mut out = String::new();
            for c in linear(base, tight).chars() {
                out.push(c);
                if !c.is_whitespace() {
                    out.push(mark);
                }
            }
            out
        }
    }
}

/// Индекс одной строкой: знаками Unicode, если они есть, иначе записью `^`/`_`
/// — однозначный индекс вплотную, прочий в скобках.
fn script_text(n: &Node, glyph: Option<&str>, sup: bool) -> String {
    if let Some(u) = glyph {
        return u.to_string();
    }
    let inner = linear(n, false);
    let sign = if sup { "^" } else { "_" };
    if inner.chars().count() == 1 {
        format!("{sign}{inner}")
    } else {
        format!("{sign}({inner})")
    }
}

/// Часть дроби: без скобок, если это атом или плотное произведение (`2a/3`).
/// В знаменателе произведение требует скобок: `1/(2a)`, иначе читается как (1/2)a.
fn factor_text(n: &Node, den: bool) -> String {
    if is_factor(n, den) {
        linear(n, false)
    } else {
        format!("({})", linear(n, false))
    }
}

fn is_factor(n: &Node, den: bool) -> bool {
    match n {
        Node::Row(ns) | Node::Glue(ns) => {
            (!den || ns.len() == 1) && ns.iter().all(|x| is_factor(x, den))
        }
        Node::Sym { cls, .. } => !matches!(cls, Bin | Rel),
        Node::Scripts { base, .. } | Node::Line { base, .. } => is_factor(base, den),
        Node::Frac(..) | Node::Binom(..) | Node::Table { .. } => false,
        _ => true,
    }
}

fn sqrt_text(index: Option<&Node>, up: Option<&str>, rad: &Node) -> String {
    let inner = factor_text(rad, true);
    match index {
        None => format!("√{inner}"),
        Some(i) => match linear(i, true).as_str() {
            "3" => format!("∛{inner}"),
            "4" => format!("∜{inner}"),
            _ => match up {
                Some(u) => format!("{u}√{inner}"),
                None => format!("√[{}]{inner}", linear(i, false)),
            },
        },
    }
}

fn table_text(env: Env, rows: &[Vec<Vec<Node>>]) -> String {
    let cell = |c: &[Node]| linear_row(c, false);
    let (l, r) = env_delims(env);
    // у cases скобка без пары — в строку она закрыта
    let r = r.or(if env == Env::Cases { Some("}") } else { None });
    if matches!(
        env,
        Env::Matrix
            | Env::Paren
            | Env::Bracket
            | Env::Brace
            | Env::Vert
            | Env::VertVert
            | Env::Cases
    ) {
        let body = rows
            .iter()
            .map(|row| row.iter().map(|c| cell(c)).collect::<Vec<_>>().join(", "))
            .collect::<Vec<_>>()
            .join("; ");
        format!("{}{body}{}", l.unwrap_or(""), r.unwrap_or(""))
    } else {
        rows.iter()
            .map(|row| row.iter().map(|c| cell(c)).collect::<Vec<_>>().join(" "))
            .collect::<Vec<_>>()
            .join("; ")
    }
}

/// Индекс без вложенной структуры: только символы, текст, интервалы и
/// скобки. Вложенный индекс, корень или линия второго уровня знаками не
/// передаются: `e^{x^2}` обязано выйти `e^(x²)`, а не `eˣ²`.
fn is_flat(n: &Node) -> bool {
    match n {
        Node::Sym { .. } | Node::Text(..) | Node::Space(_) => true,
        Node::Row(v) | Node::Glue(v) => v.iter().all(is_flat),
        Node::Delim { inner, .. } => is_flat(inner),
        Node::Frac(a, b) => is_flat(a) && is_flat(b),
        _ => false,
    }
}

/// Индекс целиком в Unicode-знаки, если замена есть у КАЖДОГО знака; знаки
/// препинания остаются собой (`x_{1,2}` → `x₁,₂`), а вот пробел уже нет:
/// надстрочный ряд с пробелом внутри (`xᵃ ᵇ`) читается как `xᵃ·b`. Нет —
/// None. В режиме `Ascii` — всегда None.
fn unicode_script(n: &Node, sup: bool, scripts: Scripts) -> Option<String> {
    if scripts == Scripts::Ascii || !is_flat(n) {
        return None;
    }
    let text = linear(n, true);
    let mut out = String::new();
    for c in text.chars() {
        if is_script_sign(c) {
            out.push(c);
            continue;
        }
        match script_char(c, sup) {
            Some(m) => out.push_str(m),
            None if matches!(c, ',' | ';' | '.' | ':' | '|' | '!') => out.push(c),
            None => return None,
        }
    }
    Some(out)
}

/// Знак уже степенной или подстрочный (верхние индексы, модификаторы,
/// фонетические расширения) — он и есть своя замена.
fn is_script_sign(c: char) -> bool {
    matches!(
        c,
        '\u{B2}' | '\u{B3}' | '\u{B9}'
            | '\u{2B0}'..='\u{2FF}'
            | '\u{2070}'..='\u{209F}'
            | '\u{1D2C}'..='\u{1D6A}'
            | '\u{1D9B}'..='\u{1DBF}'
            | '\u{2C7C}'..='\u{2C7F}'
    )
}

const SUPER_DIGITS: [&str; 10] = ["⁰", "¹", "²", "³", "⁴", "⁵", "⁶", "⁷", "⁸", "⁹"];
const SUB_DIGITS: [&str; 10] = ["₀", "₁", "₂", "₃", "₄", "₅", "₆", "₇", "₈", "₉"];

fn script_char(c: char, sup: bool) -> Option<&'static str> {
    Some(match c {
        '0'..='9' => (if sup { SUPER_DIGITS } else { SUB_DIGITS })[(c as u8 - b'0') as usize],
        '+' => {
            if sup {
                "⁺"
            } else {
                "₊"
            }
        }
        '-' | '−' => {
            if sup {
                "⁻"
            } else {
                "₋"
            }
        }
        '=' => {
            if sup {
                "⁼"
            } else {
                "₌"
            }
        }
        '(' => {
            if sup {
                "⁽"
            } else {
                "₍"
            }
        }
        ')' => {
            if sup {
                "⁾"
            } else {
                "₎"
            }
        }
        '/' => "⁄",
        _ => return letter_script(c, sup),
    })
}

/// Явная таблица: базовая буква → надстрочный или подстрочный глиф.
///
/// Записана кодовыми точками, а не глифами, и сверена с таблицами Юникода
/// по ИМЕНИ знака: ᴸ и ᴹ в редакторе неразличимы — так в таблице однажды
/// оказалась чужая буква. Что в Юникоде есть:
///
/// * надстрочные строчные латинские — все, кроме `q`; заглавные — 19 из 26
///   (нет C, F, Q, S, X, Y, Z);
/// * подстрочные строчные латинские — 17 (нет b, c, d, f, g, q, w, y, z),
///   заглавных нет вовсе;
/// * греческие надстрочные — α β γ δ θ ι υ φ χ (для ε ближайший — ᵋ,
///   open e), подстрочные — β γ ρ φ χ.
///
/// Чего здесь нет, индекс выходит записью `^` и `_` — целиком, а не по
/// знакам: `x^{q}` → `x^q`, но `x^{n}` → `xⁿ`.
fn letter_script(c: char, sup: bool) -> Option<&'static str> {
    Some(if sup {
        match c {
            'a' => "\u{1D43}",       // ᵃ MODIFIER LETTER SMALL A
            'b' => "\u{1D47}",       // ᵇ MODIFIER LETTER SMALL B
            'c' => "\u{1D9C}",       // ᶜ MODIFIER LETTER SMALL C
            'd' => "\u{1D48}",       // ᵈ MODIFIER LETTER SMALL D
            'e' => "\u{1D49}",       // ᵉ MODIFIER LETTER SMALL E
            'f' => "\u{1DA0}",       // ᶠ MODIFIER LETTER SMALL F
            'g' => "\u{1D4D}",       // ᵍ MODIFIER LETTER SMALL G
            'h' => "\u{02B0}",       // ʰ MODIFIER LETTER SMALL H
            'i' => "\u{2071}",       // ⁱ SUPERSCRIPT LATIN SMALL LETTER I
            'j' => "\u{02B2}",       // ʲ MODIFIER LETTER SMALL J
            'k' => "\u{1D4F}",       // ᵏ MODIFIER LETTER SMALL K
            'l' => "\u{02E1}",       // ˡ MODIFIER LETTER SMALL L
            'm' => "\u{1D50}",       // ᵐ MODIFIER LETTER SMALL M
            'n' => "\u{207F}",       // ⁿ SUPERSCRIPT LATIN SMALL LETTER N
            'o' => "\u{1D52}",       // ᵒ MODIFIER LETTER SMALL O
            'p' => "\u{1D56}",       // ᵖ MODIFIER LETTER SMALL P
            'r' => "\u{02B3}",       // ʳ MODIFIER LETTER SMALL R
            's' => "\u{02E2}",       // ˢ MODIFIER LETTER SMALL S
            't' => "\u{1D57}",       // ᵗ MODIFIER LETTER SMALL T
            'u' => "\u{1D58}",       // ᵘ MODIFIER LETTER SMALL U
            'v' => "\u{1D5B}",       // ᵛ MODIFIER LETTER SMALL V
            'w' => "\u{02B7}",       // ʷ MODIFIER LETTER SMALL W
            'x' => "\u{02E3}",       // ˣ MODIFIER LETTER SMALL X
            'y' => "\u{02B8}",       // ʸ MODIFIER LETTER SMALL Y
            'z' => "\u{1DBB}",       // ᶻ MODIFIER LETTER SMALL Z
            'A' => "\u{1D2C}",       // ᴬ MODIFIER LETTER CAPITAL A
            'B' => "\u{1D2E}",       // ᴮ MODIFIER LETTER CAPITAL B
            'D' => "\u{1D30}",       // ᴰ MODIFIER LETTER CAPITAL D
            'E' => "\u{1D31}",       // ᴱ MODIFIER LETTER CAPITAL E
            'G' => "\u{1D33}",       // ᴳ MODIFIER LETTER CAPITAL G
            'H' => "\u{1D34}",       // ᴴ MODIFIER LETTER CAPITAL H
            'I' => "\u{1D35}",       // ᴵ MODIFIER LETTER CAPITAL I
            'J' => "\u{1D36}",       // ᴶ MODIFIER LETTER CAPITAL J
            'K' => "\u{1D37}",       // ᴷ MODIFIER LETTER CAPITAL K
            'L' => "\u{1D38}",       // ᴸ MODIFIER LETTER CAPITAL L
            'M' => "\u{1D39}",       // ᴹ MODIFIER LETTER CAPITAL M
            'N' => "\u{1D3A}",       // ᴺ MODIFIER LETTER CAPITAL N
            'O' => "\u{1D3C}",       // ᴼ MODIFIER LETTER CAPITAL O
            'P' => "\u{1D3E}",       // ᴾ MODIFIER LETTER CAPITAL P
            'R' => "\u{1D3F}",       // ᴿ MODIFIER LETTER CAPITAL R
            'T' => "\u{1D40}",       // ᵀ MODIFIER LETTER CAPITAL T
            'U' => "\u{1D41}",       // ᵁ MODIFIER LETTER CAPITAL U
            'V' => "\u{2C7D}",       // ⱽ MODIFIER LETTER CAPITAL V
            'W' => "\u{1D42}",       // ᵂ MODIFIER LETTER CAPITAL W
            'α' => "\u{1D45}",       // ᵅ MODIFIER LETTER SMALL ALPHA
            'β' => "\u{1D5D}",       // ᵝ MODIFIER LETTER SMALL BETA
            'γ' => "\u{1D5E}",       // ᵞ MODIFIER LETTER SMALL GREEK GAMMA
            'δ' => "\u{1D5F}",       // ᵟ MODIFIER LETTER SMALL DELTA
            'ε' | 'ϵ' => "\u{1D4B}", // ᵋ MODIFIER LETTER SMALL OPEN E
            'θ' => "\u{1DBF}",       // ᶿ MODIFIER LETTER SMALL THETA
            'ι' => "\u{1DA5}",       // ᶥ MODIFIER LETTER SMALL IOTA
            'υ' => "\u{1DB7}",       // ᶷ MODIFIER LETTER SMALL UPSILON
            'φ' | 'ϕ' => "\u{1D60}", // ᵠ MODIFIER LETTER SMALL GREEK PHI
            'χ' => "\u{1D61}",       // ᵡ MODIFIER LETTER SMALL CHI
            'ə' => "\u{1D4A}",       // ᵊ MODIFIER LETTER SMALL SCHWA
            _ => return None,
        }
    } else {
        match c {
            'a' => "\u{2090}",       // ₐ LATIN SUBSCRIPT SMALL LETTER A
            'e' => "\u{2091}",       // ₑ LATIN SUBSCRIPT SMALL LETTER E
            'h' => "\u{2095}",       // ₕ LATIN SUBSCRIPT SMALL LETTER H
            'i' => "\u{1D62}",       // ᵢ LATIN SUBSCRIPT SMALL LETTER I
            'j' => "\u{2C7C}",       // ⱼ LATIN SUBSCRIPT SMALL LETTER J
            'k' => "\u{2096}",       // ₖ LATIN SUBSCRIPT SMALL LETTER K
            'l' => "\u{2097}",       // ₗ LATIN SUBSCRIPT SMALL LETTER L
            'm' => "\u{2098}",       // ₘ LATIN SUBSCRIPT SMALL LETTER M
            'n' => "\u{2099}",       // ₙ LATIN SUBSCRIPT SMALL LETTER N
            'o' => "\u{2092}",       // ₒ LATIN SUBSCRIPT SMALL LETTER O
            'p' => "\u{209A}",       // ₚ LATIN SUBSCRIPT SMALL LETTER P
            'r' => "\u{1D63}",       // ᵣ LATIN SUBSCRIPT SMALL LETTER R
            's' => "\u{209B}",       // ₛ LATIN SUBSCRIPT SMALL LETTER S
            't' => "\u{209C}",       // ₜ LATIN SUBSCRIPT SMALL LETTER T
            'u' => "\u{1D64}",       // ᵤ LATIN SUBSCRIPT SMALL LETTER U
            'v' => "\u{1D65}",       // ᵥ LATIN SUBSCRIPT SMALL LETTER V
            'x' => "\u{2093}",       // ₓ LATIN SUBSCRIPT SMALL LETTER X
            'β' => "\u{1D66}",       // ᵦ GREEK SUBSCRIPT SMALL LETTER BETA
            'γ' => "\u{1D67}",       // ᵧ GREEK SUBSCRIPT SMALL LETTER GAMMA
            'ρ' => "\u{1D68}",       // ᵨ GREEK SUBSCRIPT SMALL LETTER RHO
            'φ' | 'ϕ' => "\u{1D69}", // ᵩ GREEK SUBSCRIPT SMALL LETTER PHI
            'χ' => "\u{1D6A}",       // ᵪ GREEK SUBSCRIPT SMALL LETTER CHI
            'ə' => "\u{2094}",       // ₔ LATIN SUBSCRIPT SMALL LETTER SCHWA
            _ => return None,
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn inline(src: &str) -> String {
        super::inline(src, Scripts::Unicode)
    }

    fn d(src: &str) -> Vec<String> {
        display(src, 80, Scripts::Unicode)
    }

    fn dl(src: &str, width: usize) -> Vec<String> {
        display(src, width, Scripts::Unicode)
    }

    #[test]
    fn fraction_is_two_dimensional() {
        assert_eq!(d(r"\frac{a+b}{c}"), [" a + b", "───────", "   c"]);
    }

    #[test]
    fn numerator_is_centered_over_the_rule() {
        // правая часть длиннее — числитель и знаменатель по центру черты
        assert_eq!(d(r"\frac{1}{x + 1}"), ["   1", "───────", " x + 1"]);
    }

    #[test]
    fn roots_of_the_quadratic() {
        assert_eq!(
            d(r"x = \frac{-b \pm \sqrt{b^2 - 4ac}}{2a}"),
            [
                "            ────────",
                "     −b ± ╲╱b² − 4ac",
                "x = ─────────────────",
                "           2a",
            ]
        );
    }

    #[test]
    fn radical_with_index_and_height() {
        assert_eq!(d(r"\sqrt[3]{x^2 + 1}"), [" ³──────", "╲╱x² + 1"]);
        // подкоренное выражение из двух строк: наклонная в две ступени
        assert_eq!(
            d(r"\sqrt{\frac{a}{b}}"),
            ["   ╱───", "  ╱  a", "╲╱  ───", "     b"]
        );
        // без черты над буквой не обойтись, но один знак — в строку
        assert_eq!(
            d(r"\sqrt{2} + \sqrt[3]{x} + \sqrt[n+1]{y}"),
            ["√2 + ∛x + ⁿ⁺¹√y"]
        );
    }

    #[test]
    fn big_operator_gets_limits_above_and_below() {
        assert_eq!(d(r"\sum_{k=0}^{n} k"), ["  n", "  ∑   k", "k = 0"]);
        // пределы — только у тех, у кого они есть
        assert_eq!(d(r"\int_0^1 x^2\,dx"), ["∫₀¹ x² dx"]);
    }

    #[test]
    fn named_operator_with_limit() {
        assert_eq!(
            d(r"\lim_{x \to 0} \frac{\sin x}{x}"),
            ["       sin x", " lim  ───────", "x → 0    x"]
        );
    }

    #[test]
    fn left_right_grow_to_the_content() {
        assert_eq!(
            d(r"\left( \frac{a}{b} \right)"),
            ["⎛ a ⎞", "⎜───⎟", "⎝ b ⎠"]
        );
        assert_eq!(
            d(r"\left[ \frac{a}{b} \right]"),
            ["⎡ a ⎤", "⎢───⎥", "⎣ b ⎦"]
        );
        assert_eq!(
            d(r"\left\{ \frac{a}{b} \right\}"),
            ["⎧ a ⎫", "⎨───⎬", "⎩ b ⎭"]
        );
        // однострочное содержимое — обычные скобки
        assert_eq!(d(r"\left( a + b \right) |c|"), ["(a + b)|c|"]);
    }

    #[test]
    fn binomial_is_a_fraction_without_rule() {
        assert_eq!(d(r"\binom{n}{k}"), ["⎛ n ⎞", "⎜   ⎟", "⎝ k ⎠"]);
    }

    #[test]
    fn nested_fractions() {
        assert_eq!(
            d(r"\frac{1}{1 + \frac{1}{x}}"),
            ["    1", "─────────", "      1", " 1 + ───", "      x"]
        );
    }

    #[test]
    fn matrices_and_cases() {
        assert_eq!(
            d(r"\begin{pmatrix} a & b \\ c & d \end{pmatrix}"),
            ["⎛a  b⎞", "⎝c  d⎠"]
        );
        assert_eq!(
            d(r"\begin{vmatrix} 1 & 2 \\ 3 & 4 \end{vmatrix}"),
            ["│1  2│", "│3  4│"]
        );
        assert_eq!(
            d(r"\begin{cases} x & x > 0 \\ 0 & x = 0 \\ -x & x < 0 \end{cases}"),
            ["⎧x    x > 0", "⎨0    x = 0", "⎩−x   x < 0"]
        );
    }

    #[test]
    fn aligned_and_align() {
        assert_eq!(
            d(r"\begin{aligned} (a + b)^2 &= a^2 + 2ab + b^2 \\ &= (a + b)(a + b) \end{aligned}"),
            ["(a + b)²  = a² + 2ab + b²", "          = (a + b)(a + b)",]
        );
        assert_eq!(
            d(r"\begin{align} a &= b \\ c &= d \end{align}"),
            ["a  = b", "c  = d"]
        );
        // звезда в имени и безымянный набор строк
        assert_eq!(d(r"\begin{align*} a &= b \end{align*}"), ["a  = b"]);
        assert_eq!(d(r"a + b \\ c + d"), ["a + b", "c + d"]);
    }

    #[test]
    fn scripts_without_glyphs_stack_up_and_down() {
        // без глифов — над и под базой; вложенный индекс знаком не передаётся
        assert_eq!(d(r"w^{q}"), ["  q", "w"]);
        assert_eq!(d(r"e^{x_i}"), ["  xᵢ", "e"]);
        assert_eq!(d(r"x_{i+1}^{\Delta}"), ["  Δ", "x", "  i + 1"]);
        // у всех знаков есть замена — в строку; порядок — как в исходнике
        assert_eq!(d(r"x^{n}_{i+1}"), ["xⁿᵢ₊₁"]);
        assert_eq!(d(r"a_1 + b_{23} + c^{45}"), ["a₁ + b₂₃ + c⁴⁵"]);
    }

    #[test]
    fn wide_formula_falls_back_to_a_line_then_to_source() {
        let src = r"\alpha + \beta + \gamma + \delta + \epsilon + \zeta";
        // строка `α + β + …` длиннее 20 клеток — исходник как написан
        assert_eq!(dl(src, 20), [src]);
        // в три клетки не влезает даже строка
        assert_eq!(dl(r"\frac{a}{b}", 0), [r"\frac{a}{b}"]);
        assert_eq!(dl(r"\frac{a}{b}", 2), [r"\frac{a}{b}"]);
        assert_eq!(dl(r"\sqrt[3]{x^2}", 2), [r"\sqrt[3]{x^2}"]);
        assert_eq!(dl(r"\sqrt[3]{x^2}", 3), ["∛x²"]);
        assert_eq!(dl(r"\sqrt[3]{x^2}", 4), [" ³──", "╲╱x²"]);
        // раскладка не влезает, строка — да
        assert_eq!(dl(r"\sqrt[3]{x^3}", 3), ["∛x³"]);
        assert_eq!(dl(r"\frac{a}{b}", 6), [" a", "───", " b"]);
    }

    #[test]
    fn blank_line_separates_formulas() {
        assert_eq!(d("x\n\ny = 2x"), ["x", "", "y = 2x"]);
        assert_eq!(d("  x  \n \n\n  y  "), ["x", "", "y"]);
        assert_eq!(d(""), [""]);
        assert_eq!(d("\n\n"), [""]);
    }

    #[test]
    fn accents_and_lines() {
        assert_eq!(d(r"\hat{x} + \bar{y}"), ["x̂ + ȳ"]);
        assert_eq!(
            d(r"\overline{AB} + \underline{x + y}"),
            ["──", "AB + x + y", "     ─────"]
        );
        assert_eq!(d(r"\vec{a + b}"), ["  →", "a + b"]);
    }

    #[test]
    fn script_glyphs_follow_the_unicode_table() {
        // эталоны таблицы: чему глиф есть — знак, чему нет — запись `^` и `_`
        assert_eq!(inline(r"w^{q}"), "w^q");
        assert_eq!(inline("b_1"), "b₁");
        assert_eq!(inline("y_i"), "yᵢ");
        assert_eq!(inline("X_2"), "X₂");
        // в одной формуле — и знаки, и запись: одной буквы без глифа мало,
        // чтобы гнать всю формулу в исходник
        assert_eq!(inline(r"w^{q} + x^{n} + b_1"), "w^q + xⁿ + b₁");
        assert_eq!(inline("x_{i}^{2q}"), "xᵢ^(2q)");
        assert_eq!(inline(r"\alpha^2 + \beta_1 = \chi_r"), "α² + β₁ = χᵣ");
    }

    #[test]
    fn index_is_glyphs_all_or_none() {
        // всему индексу есть знаки — знаками; препинание остаётся собой
        assert_eq!(inline("x^{n+1}"), "xⁿ⁺¹");
        assert_eq!(inline("a_{11}"), "a₁₁");
        assert_eq!(inline("x_{1,2}"), "x₁,₂");
        assert_eq!(inline("x^{(a+b)}"), "x⁽ᵃ⁺ᵇ⁾");
        assert_eq!(inline(r"x^{\frac{1}{2}}"), "x¹⁄²");
        // хоть одному знаку нет — индекс целиком записью, не «часть так, часть так»
        assert_eq!(inline("x^{2q}"), "x^(2q)");
        assert_eq!(inline("X_{AB}"), "X_(AB)");
        assert_eq!(inline("x_{f}"), "x_f");
        // второй уровень знаками не передать: `eˣ²` читается как (eˣ)²
        assert_eq!(inline(r"e^{x^2}"), "e^(x²)");
        assert_eq!(inline(r"x^{a_1}"), "x^(a₁)");
        assert_eq!(inline(r"x_{i_{j}}"), "x_(iⱼ)");
        assert_eq!(inline(r"x^{\overline{a}}"), "x^(a̅)");
        // пробел внутри степени разбивал бы её на два ряда
        assert_eq!(inline(r"x^{a\,b}"), "x^(a b)");
        // без глифов выключная формула ставит степень над базой, индекс под ней
        assert_eq!(d(r"w^{q}"), ["  q", "w"]);
    }

    #[test]
    fn scripts_follow_the_source_order() {
        // `x_i^2` и `x^2_i` — одно и то же; в строке выходит как написано
        assert_eq!(inline("x_i^2"), "xᵢ²");
        assert_eq!(inline("x^2_i"), "x²ᵢ");
        assert_eq!(inline(r"\int_0^\infty"), "∫₀^∞");
        assert_eq!(d("x_i^2"), ["xᵢ²"]);
    }

    #[test]
    fn line_over_and_under_survives_in_one_line() {
        // в строке линия — комбинируемый знак над (под) каждым знаком выражения
        assert_eq!(inline(r"\overline{a}"), "a\u{305}");
        assert_eq!(inline(r"\underline{b}"), "b\u{332}");
        assert_eq!(inline(r"\overline{a + b}"), "a\u{305} +\u{305} b\u{305}");
        assert_eq!(dl(r"\overline{a + b}", 80), ["─────", "a + b"]);
    }

    #[test]
    fn ascii_indices_keep_caret_and_underscore() {
        // для шрифтов без знаков ⁴ и ᵢ: всегда запись — в строке
        let a = |src: &str| super::inline(src, Scripts::Ascii);
        assert_eq!(a("x^2 + y_1"), "x^2 + y_1");
        assert_eq!(a("x^{n+1} = a_{11} + b_f"), "x^(n + 1) = a_(11) + b_f");
        assert_eq!(a(r"\sqrt[5]{x} + \sqrt[3]{x}"), "√[5]x + ∛x");
        // набор автора не переписывается: ² напечатан в исходнике — так и выйдет
        assert_eq!(a("x²"), "x²");
        // …а выключная формула остаётся картинкой: степень над базой, индекс
        // под ней; знаки самой формулы (черта, корень) на месте
        assert_eq!(display("x_i^2", 80, Scripts::Ascii), ["  2", "x", "  i"]);
        assert_eq!(dl(r"\sqrt[4]{a + 1}", 80), [" ⁴─────", "╲╱a + 1"]);
        assert_eq!(
            display(r"\sqrt[4]{a + 1}", 80, Scripts::Ascii),
            [" ∜─────", "╲╱a + 1"]
        );
        assert_eq!(
            display(r"x = \frac{-b}{2a}", 80, Scripts::Ascii),
            ["     −b", "x = ────", "     2a"]
        );
    }

    #[test]
    fn script_table_has_exactly_what_unicode_has() {
        // надстрочные строчные латинские — все, кроме q
        let missing: String = ('a'..='z')
            .filter(|c| letter_script(*c, true).is_none())
            .collect();
        assert_eq!(missing, "q");
        // заглавные — 19 из 26
        let missing: String = ('A'..='Z')
            .filter(|c| letter_script(*c, true).is_none())
            .collect();
        assert_eq!(missing, "CFQSXYZ");
        // подстрочные — 17 строчных, заглавных нет вовсе
        let have: String = ('a'..='z')
            .filter(|c| letter_script(*c, false).is_some())
            .collect();
        assert_eq!(have, "aehijklmnoprstuvx");
        assert!(('A'..='Z').all(|c| letter_script(c, false).is_none()));
        // греческие: для ε ближайший — ᵋ, для ϕ тот же глиф, что для φ
        let have = |sup: bool| -> String {
            "αβγδεζηθικλμνξοπρστυφχψω"
                .chars()
                .filter(|c| letter_script(*c, sup).is_some())
                .collect()
        };
        assert_eq!(have(true), "αβγδεθιυφχ");
        assert_eq!(have(false), "βγρφχ");
        // каждый глиф — один знак шириной в клетку: иначе раскладка собьётся
        for c in 'a'..='z' {
            for sup in [true, false] {
                if let Some(g) = letter_script(c, sup) {
                    assert_eq!(g.chars().count(), 1, "{c}");
                    assert_eq!(str_width(g), 1, "{c}");
                    assert_ne!(g.chars().next(), Some(c), "{c}: глиф совпал с базой");
                }
            }
        }
        // цифры и знаки
        assert_eq!(inline("x^{2}_{1}"), "x²₁");
        assert_eq!(inline("x^{a+1}"), "xᵃ⁺¹");
        assert_eq!(inline("x^{-1}"), "x⁻¹");
        assert_eq!(inline("x^{n=}"), "xⁿ⁼");
        assert_eq!(inline("x^{(n)}"), "x⁽ⁿ⁾");
    }

    #[test]
    fn look_alike_capitals_are_pinned_by_code_point() {
        // ᴸ и ᴹ в редакторе неразличимы — таблица однажды отдала L чужому глифу;
        // заглавные закреплены кодовыми точками по именам знаков Юникода
        let cp: Vec<u32> = ('A'..='Z')
            .filter_map(|c| letter_script(c, true).map(|g| g.chars().next().unwrap() as u32))
            .collect();
        assert_eq!(
            cp,
            vec![
                0x1D2C, 0x1D2E, 0x1D30, 0x1D31, 0x1D33, 0x1D34, 0x1D35, 0x1D36, 0x1D37, 0x1D38,
                0x1D39, 0x1D3A, 0x1D3C, 0x1D3E, 0x1D3F, 0x1D40, 0x1D41, 0x2C7D, 0x1D42,
            ]
        );
        // у строчных степень и индекс — разные знаки
        for c in 'a'..='z' {
            if let (Some(u), Some(d)) = (letter_script(c, true), letter_script(c, false)) {
                assert_ne!(u, d, "{c}: степень и индекс — один глиф");
            }
        }
    }

    #[test]
    fn spacing_follows_atom_classes() {
        // пробелы в исходнике ни на что не влияют
        assert_eq!(inline(r"a+b"), inline(r"a  +  b"));
        assert_eq!(inline(r"a+b"), "a + b");
        assert_eq!(inline(r"a,b"), "a, b");
        assert_eq!(inline(r"2\sin x\cos y"), "2 sin x cos y");
        assert_eq!(inline(r"a \cdot b \pm c"), "a · b ± c");
        // унарный минус — без интервала
        assert_eq!(inline(r"-x + y"), "−x + y");
        assert_eq!(
            inline(r"x = -1 \quad \{-1\} \quad f(-x)"),
            "x = −1  {−1}  f(−x)"
        );
        assert_eq!(inline(r"a - -b"), "a − −b");
        // после интервала знак остаётся бинарным — как в TeX
        assert_eq!(inline(r"a \quad -b"), "a  − b");
        // соседние дроби не склеиваются
        assert_eq!(inline(r"\frac{1}{2}\frac{x}{3}"), "1/2 x/3");
        assert_eq!(inline(r"(a+b)^{-n}"), "(a + b)⁻ⁿ");
    }

    #[test]
    fn inline_is_one_line() {
        assert_eq!(inline(r"x^2 + y_1"), "x² + y₁");
        assert_eq!(inline(r"\frac{a+b}{c}"), "(a + b)/c");
        assert_eq!(
            inline(r"\sqrt{2} \sqrt{a+b} \sqrt[3]{x} \sqrt[n+1]{x}"),
            "√2√(a + b)∛xⁿ⁺¹√x"
        );
        assert_eq!(inline(r"\sum_{k=0}^n k \quad \int_0^1 f"), "∑ₖ₌₀ⁿ k  ∫₀¹ f");
        assert_eq!(inline(r"x^{a+b} y_{i,j} z_{a+b}"), "xᵃ⁺ᵇyᵢ,ⱼz_(a + b)");
        assert_eq!(
            inline(r"(a+b)^{-1} x^{T} A^{-1} e^{-\lambda t}"),
            "(a + b)⁻¹xᵀA⁻¹e^(−λt)"
        );
        assert_eq!(inline(r"a + b \\ c + d"), "a + b; c + d");
        assert_eq!(inline(r""), "");
    }

    #[test]
    fn inline_fraction_parenthesizes_what_is_not_a_factor() {
        assert_eq!(
            inline(r"\frac{1}{2a} \frac{2a}{3} \frac{-1}{2} \frac{x_n}{2}"),
            "1/(2a) 2a/3 (−1)/2 xₙ/2"
        );
        assert_eq!(inline(r"\sqrt{2a}"), "√(2a)");
    }

    #[test]
    fn inline_tables() {
        assert_eq!(
            inline(r"\begin{pmatrix} a & b \\ c & d \end{pmatrix}"),
            "(a, b; c, d)"
        );
        assert_eq!(inline(r"\begin{vmatrix} a \end{vmatrix}"), "|a|");
        assert_eq!(
            inline(r"\begin{cases} 1 & x \\ 2 & y \end{cases}"),
            "{1, x; 2, y}"
        );
        assert_eq!(
            inline(r"\begin{aligned} a &= b \\ c &= d \end{aligned}"),
            "a = b; c = d"
        );
    }

    #[test]
    fn text_keeps_its_spaces() {
        assert_eq!(
            inline(r"\text{if } x > 0 \text{ then } y"),
            "if x > 0 then y"
        );
        assert_eq!(inline(r"a \text{ и } b"), "a и b");
        // пунктуация внутри текста прилипает к соседнему атому
        assert_eq!(inline(r"A > 0 \text{, то } B"), "A > 0, то B");
        assert_eq!(inline(r"x \pmod{n} \quad a \bmod b"), "x (mod n)  a mod b");
    }

    #[test]
    fn commands_become_signs() {
        assert_eq!(
            inline(r"\alpha\beta \le \ne \ge \infty \to \pi"),
            "αβ ≤≠≥ ∞ → π"
        );
        assert_eq!(inline(r"\mathbb{R}^n \mathbb{1}"), "ℝⁿ𝟙");
        assert_eq!(inline(r"a \not= b"), "a ≠ b");
        assert_eq!(inline(r"f\colon X \to Y"), "f: X → Y");
        assert_eq!(
            inline(r"a\colon=b"),
            "a: = b",
            "интервал после пунктуации — как в TeX"
        );
        assert_eq!(inline(r"x\quad y \qquad z"), "x  y    z");
        assert_eq!(inline(r"\{a\} \_ \# \%"), "{a}_#%");
    }

    #[test]
    fn unknown_commands_stay_as_written() {
        assert_eq!(inline(r"\foo{x} + \bar{y}"), "\\foo{x} + ȳ");
        assert_eq!(inline(r"\textcolor{red}{x} + 1"), "\\textcolor{red}{x} + 1");
        assert_eq!(inline(r"\Huge x"), "\\Huge x");
        assert_eq!(dl(r"\Huge x", 80), ["\\Huge x"]);
    }

    #[test]
    fn labelled_arrows_and_command_delimiters() {
        assert_eq!(dl(r"A \xrightarrow{f} B", 80), ["  f", "A → B"]);
        assert_eq!(
            dl(r"A \xleftarrow[below]{above} B", 80),
            ["  above", "A   ←   B", "  below"]
        );
        assert_eq!(inline(r"A \xrightarrow{f} B"), "A →ᶠ B");
        assert_eq!(
            inline(r"\floor{x + 1} \ceil{y} \abs{z} \norm{v}"),
            "⌊x + 1⌋⌈y⌉|z|‖v‖"
        );
        // команды размера: остаётся сам ограничитель, ряд не разрывается
        assert_eq!(inline(r"\bigl( a \bigr) \Big[ b \Big]"), "(a)[b]");
        assert_eq!(inline(r"\left( a \middle| b \right)"), "(a|b)");
        assert_eq!(
            inline(r"\textbackslash \mathdollar \lbrack x \rbrack"),
            "\\$[x]"
        );
        assert_eq!(inline(r"\ref{eq:1} \eqref{eq:2}"), "eq:1 (eq:2)");
        assert_eq!(
            inline(r"a\hspace{1em}b \operatorname*{arg\,max} x"),
            "a b arg max x"
        );
    }

    #[test]
    fn broken_source_loses_nothing() {
        assert_eq!(inline(r"x^{2"), "x²");
        assert_eq!(inline(r"x}"), "x}");
        assert_eq!(
            inline(r"a \right) b & c \end{foo} d"),
            "a\\right)b c\\end{foo} d"
        );
        assert_eq!(
            dl(r"a \right) b & c \end{foo} d", 80),
            ["a\\right)b  c\\end{foo} d"]
        );
        assert_eq!(inline(r"\begin{matrix} a & b"), "a, b");
    }

    #[test]
    fn long_formula_is_linear() {
        // 50 000 атомов в одном ряду. Раскладка обязана быть линейной:
        // пока ширина каждой строки мерилась заново на каждую коробку,
        // 32 000 атомов рисовались пять секунд
        let src = "a+".repeat(50_000);
        let started = std::time::Instant::now();
        assert_eq!(dl(&src, 80), vec![src.clone()], "исходник как есть");
        let one_line = inline(&src);
        assert!(
            one_line.starts_with("a + a + a + "),
            "интервалы расставлены"
        );
        assert!(one_line.ends_with('+'), "ни один атом не потерян");
        assert!(
            started.elapsed() < std::time::Duration::from_secs(4),
            "{:?}",
            started.elapsed()
        );
    }

    #[test]
    fn no_panics_on_any_cut() {
        let corpus = [
            r"x = \frac{-b \pm \sqrt{b^2 - 4ac}}{2a}",
            r"\left( \frac{a+b}{c} \right)^{n+1}",
            r"\sum_{k=0}^{n} \binom{n}{k} = 2^n",
            r"\begin{pmatrix} a & b \\ c & d \end{pmatrix}",
            r"\begin{cases} \frac{1}{x} & x \ne 0 \\ \infty & x = 0 \end{cases}",
            r"\begin{aligned} a &= b \\ &= \hat{c}_{d}^{e} \end{aligned}",
            r"\sqrt[3]{\frac{p}{q}} \text{ и } \textcolor{red}{x} \foo",
            r"\substack{a \\ b} \overline{x} \underbrace{y}_{z}",
            r"α + β ^ _ { } \\ & % \( \[ \end \right",
        ];
        for src in corpus {
            let mut cuts = (0..=src.len()).filter(|i| src.is_char_boundary(*i));
            for i in cuts.by_ref() {
                for part in [&src[..i], &src[i..]] {
                    for w in [0, 1, 3, 7, 40] {
                        // не шире поля — или исходник как написан
                        for line in dl(part, w) {
                            assert!(
                                str_width(&line) <= w || part.lines().any(|l| l == line),
                                "{part:?} @ {w}: {line:?}"
                            );
                        }
                    }
                    let _ = inline(part);
                }
            }
        }
    }
}

#[cfg(test)]
mod dbg_tmp {
    #[test]
    fn dbg_tokens() {
        let t = super::tokenize("a%q\n+b");
        eprintln!("токены: {:?}", t.items);
        let out = super::inline("a%q\n+b", super::Scripts::Unicode);
        eprintln!("рендер: {out:?}");
        let _ = std::io::Write::flush(&mut std::io::stderr());
    }
}
